//! AI の作業の記録（#127）を読み、作業台（stage_view.rs）に出すまでの進み具合を持つ。
//!
//! - この Mac の AI・Copilot・WebMCP で来た外の AI の、どれも同じ記録から出す
//! - 動いているあいだは短い間隔で読み直す。Sheaf の画面を離れても、隅の知らせ（agent_live.rs）に出し続ける

use std::cell::RefCell;

use eframe::egui;
use paper_reader_shared::agent_run::{AgentRun, RunEntry, RunStart, for_replay, stage};
use paper_reader_shared::sheaf_chat::Readiness;

/// 動いているあいだに読み直す間隔（秒）
const LIVE_EVERY: f64 = 0.9;
/// 外の AI が始めるのを待つ間隔（秒。AI に任せた Sheaf を開いているとき）
const IDLE_EVERY: f64 = 4.0;

#[derive(Default)]
struct State {
    sheaf: i64,
    /// 新しい順
    runs: Vec<AgentRun>,
    loaded: bool,
    loading: bool,
    error: Option<String>,
    /// 本文を取り込み終えたら、この Mac の AI に任せる Sheaf
    wanted: Option<i64>,
    next_at: f64,
    /// 出している記録（None なら台を出さない）
    shown: Option<i64>,
    timeline: Vec<RunEntry>,
    /// 台の時刻（timeline の上のミリ秒）
    cursor: f64,
    playing: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn now_secs() -> i64 {
    (js_sys::Date::now() / 1_000.0) as i64
}

impl State {
    fn end(&self) -> f64 {
        self.timeline.last().map_or(0.0, |e| f64::from(e.at))
    }

    fn live(&self) -> bool {
        self.runs.first().is_some_and(|r| r.live(now_secs()))
    }

    /// 記録を差し替える。動いているものが増えたら、増えた分だけ動かす。
    fn set(&mut self, runs: Vec<AgentRun>) {
        let was = self.runs.first().map(|r| (r.id, r.ended()));
        self.runs = runs;
        self.loaded = true;
        let Some(first) = self.runs.first() else {
            return;
        };
        let started = was.is_none_or(|(id, _)| id != first.id) && first.live(now_secs());
        if started {
            // 始まったばかりの作業は、台を開いて頭から動かす
            self.shown = Some(first.id);
            self.cursor = 0.0;
            self.playing = true;
        }
        let Some(run) = self.runs.iter().find(|r| Some(r.id) == self.shown) else {
            return;
        };
        if started || run.entries.len() < self.timeline.len() {
            self.timeline = for_replay(&run.entries);
            return;
        }
        // 続きは、いまの時刻のあとに足す（先へ進んだ時刻より前に置くと、動きが見えない）
        let fresh = for_replay(&run.entries[self.timeline.len()..]);
        if !fresh.is_empty() {
            let base = self.cursor.max(self.end()) as u32 + 1;
            self.timeline.extend(fresh.into_iter().map(|e| RunEntry {
                at: base + e.at,
                event: e.event,
            }));
            self.playing = true;
        }
    }
}

/// この Sheaf の記録を見始める。
pub fn watch(ctx: &egui::Context, sheaf: i64) {
    let changed = with(|s| {
        if s.sheaf == sheaf {
            return false;
        }
        // ほかの Sheaf で動いているものがあれば、終わるまでそちらを見続ける
        *s = State {
            sheaf,
            ..Default::default()
        };
        true
    });
    if changed {
        load(ctx);
    }
}

/// いま読み直す（この画面で AI が何かしたとき）。
pub fn touch(ctx: &egui::Context, sheaf: i64) {
    watch(ctx, sheaf);
    load(ctx);
}

fn load(ctx: &egui::Context) {
    let Some(sheaf) = with(|s| {
        if s.loading || s.sheaf == 0 {
            return None;
        }
        s.loading = true;
        Some(s.sheaf)
    }) else {
        return;
    };
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_runs(sheaf).await;
        apply(&ctx, sheaf, r);
    });
}

fn apply(
    ctx: &egui::Context,
    sheaf: i64,
    r: Result<paper_reader_shared::agent_run::RunsResponse, String>,
) {
    let finished = with(|s| {
        if s.sheaf != sheaf {
            return false;
        }
        s.loading = false;
        let was_live = s.live();
        match r {
            Ok(r) => {
                s.set(r.runs);
                s.error = None;
            }
            Err(e) => s.error = Some(e),
        }
        was_live && !s.live()
    });
    if finished {
        // 仕上がった下書きを、すぐ見られるようにする
        crate::sheaf_view::mark_changed(ctx);
    }
    ctx.request_repaint();
}

/// 毎フレーム: 時間が来たら読み直す。`waiting` は、外の AI が始めるのを待つ画面か。
pub fn tick(ctx: &egui::Context, waiting: bool) {
    let now = ctx.input(|i| i.time);
    let every = with(|s| {
        if s.live() {
            Some(LIVE_EVERY)
        } else if waiting && s.sheaf != 0 {
            Some(IDLE_EVERY)
        } else {
            None
        }
    });
    let Some(every) = every else { return };
    let due = with(|s| {
        if now < s.next_at {
            return false;
        }
        s.next_at = now + every;
        true
    });
    if due {
        load(ctx);
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(every));
}

/// この Mac の AI か、Copilot に頼む。
/// この Mac の AI に任せる。まだ読めていない論文は、先に本文を取り込む（[`preparing`] が続きをする）。
pub fn start_local(sheaf: i64) {
    with(|s| {
        s.wanted = Some(sheaf);
        s.error = None;
    });
}

pub fn cancel_local() {
    with(|s| s.wanted = None);
}

/// 任せる前の取り込みの進み具合（済んだ本数・全部の本数）。終わったら始める。毎フレーム呼ぶ。
pub fn preparing(ctx: &egui::Context, sheaf: i64) -> Option<(usize, usize)> {
    if with(|s| s.wanted != Some(sheaf)) {
        return None;
    }
    let error = match crate::sheaf_chat_view::prepare(ctx, sheaf) {
        Ok(None) => return Some((0, 0)),
        Ok(Some(Readiness::Waiting { done, all })) => return Some((done, all)),
        Ok(Some(Readiness::Ready)) => None,
        Ok(Some(Readiness::Nothing)) => Some(
            "本文を読める論文がありません。PDF だけの論文は、1 度開くと読めるようになります".into(),
        ),
        Err(e) => Some(e),
    };
    cancel_local();
    match error {
        Some(e) => with(|s| {
            s.sheaf = sheaf;
            s.error = Some(e);
        }),
        None => start(ctx, sheaf, RunStart::default()),
    }
    None
}

pub fn start(ctx: &egui::Context, sheaf: i64, req: RunStart) {
    watch(ctx, sheaf);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::start_run(sheaf, &req).await;
        apply(&ctx, sheaf, r);
    });
}

pub fn stop(ctx: &egui::Context) {
    let Some((sheaf, run)) = with(|s| Some((s.sheaf, s.runs.first()?.id))) else {
        return;
    };
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = match crate::api::stop_run(sheaf, run).await {
            Ok(()) => crate::api::fetch_runs(sheaf).await,
            Err(e) => Err(e),
        };
        apply(&ctx, sheaf, r);
    });
}

/// 前の作業を、頭から見直す。
pub fn replay(run: i64) {
    with(|s| {
        if let Some(r) = s.runs.iter().find(|r| r.id == run) {
            s.timeline = for_replay(&r.entries);
            s.shown = Some(run);
            s.cursor = 0.0;
            s.playing = true;
        }
    });
}

pub fn close_stage() {
    with(|s| s.shown = None);
}

pub fn seek(at: f64) {
    with(|s| {
        s.cursor = at.clamp(0.0, s.end());
        s.playing = false;
    });
}

/// 見直せる作業（番号・だれが・いつ）。
pub fn past(sheaf: i64) -> Vec<(i64, String, i64)> {
    with(|s| {
        if s.sheaf != sheaf {
            return Vec::new();
        }
        s.runs
            .iter()
            .map(|r| (r.id, r.ai.clone(), r.started_at))
            .collect()
    })
}

pub fn error(sheaf: i64) -> Option<String> {
    with(|s| s.error.clone().filter(|_| s.sheaf == sheaf))
}

/// この Mac の AI か Copilot が動いているか（外の AI が動いていても、頼める）。
pub fn is_busy(sheaf: i64) -> bool {
    with(|s| s.sheaf == sheaf && s.runs.iter().any(|r| r.inside() && !r.ended()))
}

/// 台に出すもの。
pub struct Scene {
    pub ai: String,
    pub run: i64,
    pub timeline: Vec<RunEntry>,
    pub cursor: f64,
    pub end: f64,
    /// 本当の作業が続いている
    pub live: bool,
    /// サーバーの中で動く AI か（ここから止められる）
    pub inside: bool,
    pub playing: bool,
    /// 始めてからの、実際の時間（秒）
    pub took: u32,
}

/// 台の時刻を進めて、いまの場面を返す（台を出さないなら None）。
pub fn scene(ctx: &egui::Context, sheaf: i64) -> Option<Scene> {
    let dt = f64::from(ctx.input(|i| i.stable_dt)).min(0.1) * 1_000.0;
    let still = crate::pdf_guide::reduced_motion();
    with(|s| {
        if s.sheaf != sheaf {
            return None;
        }
        let shown = s.shown?;
        let end = s.end();
        if still {
            s.cursor = if s.playing { end } else { s.cursor };
            s.playing = false;
        } else if s.playing {
            // 最後の動き（糸・文字）が終わるまで、少しだけ先へ進める
            s.cursor += dt;
            if s.cursor >= end + TAIL_MS {
                s.cursor = end + TAIL_MS;
                s.playing = false;
            }
        }
        let run = s.runs.iter().find(|r| r.id == shown)?;
        if run.entries.is_empty() {
            return None;
        }
        Some(Scene {
            ai: run.ai.clone(),
            run: shown,
            timeline: s.timeline.clone(),
            cursor: s.cursor,
            end,
            live: run.live(now_secs()),
            inside: run.inside(),
            playing: s.playing,
            took: run.entries.last().map_or(0, |e| e.at / 1_000),
        })
    })
}

/// 最後の記録のあと、動きが終わるまでの時間
const TAIL_MS: f64 = 3_000.0;

/// 隅の知らせに出す文（動いている作業の、いましていること）。
pub fn headline() -> Option<(i64, String)> {
    with(|s| {
        let run = s.runs.first().filter(|r| r.live(now_secs()))?;
        let now = stage(&run.entries, u32::MAX).now;
        Some((s.sheaf, format!("{}: {now}", run.ai)))
    })
}
