//! 開発: アプリから Claude Code で Issue を実装する画面（⚙ の「🛠 Issue を実装する」）。
//!
//! Issue を選んで「実装を始める」を押すと、Mac の Claude Code が実装して PR にする（マージと反映はしない）。
//! 実行前と実行後の Claude の利用状況（5 時間枠・7 日枠）と、その実行で使ったトークンを出す。
//! サーバーの `DEV_RUNNER_TOKEN` と同じトークンを、この端末に保存して送る。

use std::collections::BTreeSet;

use eframe::egui::{self, RichText};
use paper_reader_shared::{
    ClaudeLimits, ClaudeUsage, DevIssue, DevIssuesResponse, DevLogKind, DevRun, DevRunRequest,
    DevStateResponse, DevStatus, LimitWindow, MAX_DEV_ISSUES,
};

use crate::app::notice;
use crate::dom;
use crate::state::SharedRef;
use crate::theme::{self, Palette};

const TOKEN_KEY: &str = "paper-reader-dev-token";
/// 実行中に状態を読みに行く間隔（秒）
const POLL_SECS: f64 = 3.0;
/// 画面に出すログの行数
const LOG_LINES: usize = 60;

#[derive(Default)]
pub struct DevPanel {
    pub open: bool,
    /// 保存したトークン（tailnet の利用者・Mac 上からならサーバーが要らないとするので、たいていは空）
    token: String,
    /// サーバーがトークンを求めた（401）。入力欄を出す
    need_token: bool,
    token_input: String,
    issues: Option<Vec<DevIssue>>,
    selected: BTreeSet<u32>,
    state: Option<DevStateResponse>,
    error: Option<String>,
    busy: Option<&'static str>,
    /// 最後に状態を読みに行った時刻（秒）
    polled_at: f64,
    polling: bool,
}

impl DevPanel {
    /// 画面の大きさを測り直すための値（中身が大きく変わったら変わる）。
    pub fn layout_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.need_token.hash(&mut h);
        self.issues.as_ref().map(Vec::len).hash(&mut h);
        self.error.is_some().hash(&mut h);
        self.busy.hash(&mut h);
        self.state
            .as_ref()
            .and_then(|s| s.run.as_ref())
            .map(|r| (r.id, r.status as u8, r.after.is_some(), r.summary.len()))
            .hash(&mut h);
        h.finish()
    }
}

fn now_secs() -> f64 {
    js_sys::Date::now() / 1000.0
}

/// 開く。保存したトークンがあれば状態と Issue を読みに行く。
pub fn open(shared: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = shared.borrow_mut();
        let d = &mut s.dev;
        d.open = true;
        d.error = None;
        if d.token.is_empty() {
            d.token = dom::load_string(TOKEN_KEY);
        }
    }
    if !shared.borrow().dev.need_token {
        refresh_state(shared, ctx);
        load_issues(shared, ctx);
    }
}

fn token(shared: &SharedRef) -> String {
    shared.borrow().dev.token.clone()
}

/// 401（トークンが要る・違う）ならトークンを忘れて入れてもらう。
fn fail(shared: &SharedRef, e: String) {
    let mut s = shared.borrow_mut();
    let d = &mut s.dev;
    if e.contains("トークンが違います") {
        d.token.clear();
        dom::save_string(TOKEN_KEY, "");
        d.need_token = true;
    }
    d.error = Some(e);
}

fn refresh_state(shared: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = shared.borrow_mut();
        if s.dev.polling {
            return;
        }
        s.dev.polling = true;
        s.dev.polled_at = now_secs();
    }
    let shared = shared.clone();
    let ctx = ctx.clone();
    let token = token(&shared);
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::dev_request::<DevStateResponse>("/api/dev/state", &token, None).await;
        shared.borrow_mut().dev.polling = false;
        match r {
            Ok(st) => shared.borrow_mut().dev.state = Some(st),
            Err(e) => fail(&shared, e),
        }
        ctx.request_repaint();
    });
}

fn load_issues(shared: &SharedRef, ctx: &egui::Context) {
    shared.borrow_mut().dev.busy = Some("Issue を読み込んでいます…");
    let shared = shared.clone();
    let ctx = ctx.clone();
    let token = token(&shared);
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::dev_request::<DevIssuesResponse>("/api/dev/issues", &token, None).await;
        shared.borrow_mut().dev.busy = None;
        match r {
            Ok(list) => {
                let mut s = shared.borrow_mut();
                let d = &mut s.dev;
                d.selected
                    .retain(|n| list.items.iter().any(|i| i.number == *n));
                d.issues = Some(list.items);
                d.error = None;
            }
            Err(e) => fail(&shared, e),
        }
        ctx.request_repaint();
    });
}

fn probe(shared: &SharedRef, ctx: &egui::Context) {
    shared.borrow_mut().dev.busy = Some("Claude の利用状況を確かめています…");
    let shared = shared.clone();
    let ctx = ctx.clone();
    let token = token(&shared);
    wasm_bindgen_futures::spawn_local(async move {
        let r =
            crate::api::dev_request::<ClaudeLimits>("/api/dev/limits", &token, Some("{}".into()))
                .await;
        shared.borrow_mut().dev.busy = None;
        match r {
            Ok(limits) => {
                let mut s = shared.borrow_mut();
                let st = s.dev.state.get_or_insert_with(DevStateResponse::default);
                st.limits = Some(limits);
            }
            Err(e) => fail(&shared, e),
        }
        ctx.request_repaint();
    });
}

fn start(shared: &SharedRef, ctx: &egui::Context) {
    let issues: Vec<u32> = shared.borrow().dev.selected.iter().copied().collect();
    let Ok(body) = serde_json::to_string(&DevRunRequest { issues }) else {
        return;
    };
    shared.borrow_mut().dev.busy =
        Some("作業用の clone を最新にして、Claude Code を起動しています…");
    let shared = shared.clone();
    let ctx = ctx.clone();
    let token = token(&shared);
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::dev_request::<DevRun>("/api/dev/run", &token, Some(body)).await;
        shared.borrow_mut().dev.busy = None;
        match r {
            Ok(run) => {
                let mut s = shared.borrow_mut();
                let d = &mut s.dev;
                d.selected.clear();
                d.error = None;
                d.state.get_or_insert_with(DevStateResponse::default).run = Some(run);
            }
            Err(e) => fail(&shared, e),
        }
        ctx.request_repaint();
    });
}

/// 止まった実行（利用枠の上限・失敗・停止）を、同じセッションで続きから再開する。
fn resume(shared: &SharedRef, ctx: &egui::Context) {
    shared.borrow_mut().dev.busy = Some("続きから再開しています…");
    let shared = shared.clone();
    let ctx = ctx.clone();
    let token = token(&shared);
    wasm_bindgen_futures::spawn_local(async move {
        let r =
            crate::api::dev_request::<DevRun>("/api/dev/resume", &token, Some("{}".into())).await;
        shared.borrow_mut().dev.busy = None;
        match r {
            Ok(run) => {
                let mut s = shared.borrow_mut();
                s.dev.error = None;
                s.dev
                    .state
                    .get_or_insert_with(DevStateResponse::default)
                    .run = Some(run);
            }
            Err(e) => fail(&shared, e),
        }
        ctx.request_repaint();
    });
}

/// 実行中か、利用枠の回復を待っているか。
fn is_active(status: DevStatus) -> bool {
    matches!(status, DevStatus::Running | DevStatus::Waiting)
}

fn stop(shared: &SharedRef, ctx: &egui::Context) {
    let shared = shared.clone();
    let ctx = ctx.clone();
    let token = token(&shared);
    wasm_bindgen_futures::spawn_local(async move {
        let r =
            crate::api::dev_request::<DevStateResponse>("/api/dev/stop", &token, Some("{}".into()))
                .await;
        match r {
            Ok(st) => shared.borrow_mut().dev.state = Some(st),
            Err(e) => fail(&shared, e),
        }
        ctx.request_repaint();
    });
}

/// モーダルの中身。閉じるボタンが押されたら true。
pub fn body(shared: &SharedRef, ui: &mut egui::Ui, p: &Palette) -> bool {
    let ctx = ui.ctx().clone();
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("🛠 Issue を実装する")
                .size(18.0)
                .strong()
                .color(p.strong),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("✕").color(p.weak)).frame(false))
                .on_hover_text("閉じる（実行は続きます）")
                .clicked()
            {
                close = true;
            }
        });
    });
    ui.label(
        RichText::new(
            "選んだ Issue を、この Mac の Claude Code が実装して PR にします（マージと反映はしません。GitHub で確かめてからマージしてください）。",
        )
        .size(12.5)
        .color(p.weak),
    );
    ui.add_space(6.0);

    if shared.borrow().dev.need_token {
        token_form(shared, ui, p, &ctx);
        return close;
    }

    let (state, issues, error, busy) = {
        let s = shared.borrow();
        let d = &s.dev;
        (d.state.clone(), d.issues.clone(), d.error.clone(), d.busy)
    };
    if let Some(e) = &error {
        notice(ui, p, e);
    }
    if let Some(text) = busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(text).size(12.5).color(p.weak));
        });
    }
    let run = state.as_ref().and_then(|s| s.run.clone());
    let running = run.as_ref().is_some_and(|r| is_active(r.status));

    // 利用状況
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Claude の利用状況")
                .size(13.0)
                .strong()
                .color(p.strong),
        );
        if busy.is_none()
            && !running
            && theme::subtle_button(ui, "↻ 確かめる")
                .on_hover_text("小さな問い合わせを 1 回して、今の利用状況を取ります")
                .clicked()
        {
            probe(shared, &ctx);
        }
    });
    match state.as_ref().and_then(|s| s.limits.as_ref()) {
        Some(l) => limits_view(ui, p, l),
        None => {
            ui.label(
                RichText::new("まだ確かめていません（実行を始めると、その時点の状況も記録します）")
                    .size(12.5)
                    .color(p.weak),
            );
        }
    }
    ui.add_space(8.0);

    if let Some(run) = &run {
        run_view(shared, ui, p, &ctx, run);
        ui.add_space(8.0);
        // 実行中は状態を読みに行く
        if running {
            if now_secs() - shared.borrow().dev.polled_at >= POLL_SECS {
                refresh_state(shared, &ctx);
            }
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(POLL_SECS));
        }
    }

    if !running {
        issues_view(shared, ui, p, &ctx, issues.as_deref(), busy.is_some());
    }
    ui.add_space(6.0);
    let has_token = !shared.borrow().dev.token.is_empty();
    if has_token
        && ui
            .small_button("トークンを忘れる")
            .on_hover_text("この端末に保存したトークンを消します")
            .clicked()
    {
        let mut s = shared.borrow_mut();
        s.dev.token.clear();
        dom::save_string(TOKEN_KEY, "");
    }
    close
}

fn token_form(shared: &SharedRef, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    if let Some(e) = shared.borrow().dev.error.clone() {
        notice(ui, p, &e);
    }
    ui.label(
        RichText::new("この端末は tailnet の利用者として確かめられないため、トークンが要ります。サーバーの .env の DEV_RUNNER_TOKEN と同じ値を入れてください（この端末に保存します）。")
            .size(12.5)
            .color(p.text),
    );
    let mut submit = false;
    {
        let mut s = shared.borrow_mut();
        let r = ui.add(
            egui::TextEdit::singleline(&mut s.dev.token_input)
                .password(true)
                .hint_text("DEV_RUNNER_TOKEN")
                .desired_width(f32::INFINITY),
        );
        submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    }
    let empty = shared.borrow().dev.token_input.trim().is_empty();
    submit |= theme::primary_button(ui, "保存して開く", !empty).clicked();
    if submit && !empty {
        {
            let mut s = shared.borrow_mut();
            let d = &mut s.dev;
            d.token = std::mem::take(&mut d.token_input).trim().to_string();
            d.error = None;
            d.need_token = false;
            dom::save_string(TOKEN_KEY, &d.token);
        }
        open(shared, ctx);
    }
}

fn percent(w: &LimitWindow) -> String {
    format!("{:.0}%", (w.utilization * 100.0).clamp(0.0, 100.0))
}

fn format_time(secs: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(secs as f64 * 1000.0));
    format!(
        "{}/{} {:02}:{:02}",
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes()
    )
}

fn limits_view(ui: &mut egui::Ui, p: &Palette, l: &ClaudeLimits) {
    for (name, w) in [("5 時間枠", l.five_hour), ("7 日枠", l.seven_day)] {
        let Some(w) = w else {
            continue;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).size(12.5).color(p.text));
            ui.add(
                egui::ProgressBar::new(w.utilization.clamp(0.0, 1.0) as f32)
                    .desired_width(120.0)
                    .text(percent(&w)),
            );
            ui.label(
                RichText::new(format!("{} にリセット", format_time(w.resets_at)))
                    .size(11.5)
                    .color(p.weak),
            );
        });
    }
    ui.label(
        RichText::new(format!("確かめた時刻: {}", format_time(l.checked_at)))
            .size(11.0)
            .color(p.weak),
    );
}

fn run_view(shared: &SharedRef, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, run: &DevRun) {
    let issues = run
        .issues
        .iter()
        .map(|n| format!("#{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    theme::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let (label, color) = match run.status {
                DevStatus::Running => ("実行中", p.accent),
                DevStatus::Waiting => ("利用枠の回復待ち", p.accent),
                DevStatus::Done => ("完了", p.ok),
                DevStatus::Failed => ("失敗", p.error),
                DevStatus::Stopped => ("停止", p.weak),
            };
            if run.status == DevStatus::Running {
                ui.spinner();
            }
            ui.label(RichText::new(label).strong().color(color));
            ui.label(
                RichText::new(format!("{issues}（{} 開始）", format_time(run.started_at)))
                    .size(12.5)
                    .color(p.text),
            );
            if is_active(run.status) && theme::subtle_button(ui, "停止").clicked() {
                stop(shared, ctx);
            }
        });
        if run.status == DevStatus::Waiting {
            ui.horizontal_wrapped(|ui| {
                let when = run
                    .resume_at
                    .map(|t| format!("{} ごろ", format_time(t)))
                    .unwrap_or_else(|| "枠が戻ったら".into());
                ui.label(
                    RichText::new(format!(
                        "利用枠を使い切ったので待っています。{when}、同じセッションで自動で続きから再開します。"
                    ))
                    .size(12.5)
                    .color(p.text),
                );
                if theme::subtle_button(ui, "今すぐ再開")
                    .on_hover_text("待たずに再開します（枠が戻っていなければ、また待ちます）")
                    .clicked()
                {
                    resume(shared, ctx);
                }
            });
        }
        let resumable = matches!(run.status, DevStatus::Failed | DevStatus::Stopped)
            && !run.session_id.is_empty();
        if resumable {
            ui.horizontal_wrapped(|ui| {
                if theme::primary_button(ui, "▶ 続きから再開", true)
                    .on_hover_text("同じ Claude Code のセッションで、止まったところから続けます")
                    .clicked()
                {
                    resume(shared, ctx);
                }
            });
        }
        if run.resumes > 0 {
            ui.label(
                RichText::new(format!("続きから再開した回数: {}", run.resumes))
                    .size(11.5)
                    .color(p.weak),
            );
        }
        // 実行前 → 実行後
        if run.before.is_some() || run.after.is_some() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("利用状況（実行前 → 実行後）")
                    .size(12.5)
                    .strong()
                    .color(p.strong),
            );
            for (name, pick) in [
                (
                    "5 時間枠",
                    (|l: &ClaudeLimits| l.five_hour) as fn(&ClaudeLimits) -> Option<LimitWindow>,
                ),
                ("7 日枠", |l: &ClaudeLimits| l.seven_day),
            ] {
                let before = run.before.as_ref().and_then(pick).map(|w| percent(&w));
                let after = run.after.as_ref().and_then(pick).map(|w| percent(&w));
                ui.label(
                    RichText::new(format!(
                        "{name}: {} → {}",
                        before.as_deref().unwrap_or("?"),
                        after.as_deref().unwrap_or(if is_active(run.status) {
                            "（実行中）"
                        } else {
                            "?"
                        })
                    ))
                    .size(12.5)
                    .color(p.text),
                );
            }
        }
        if let Some(u) = &run.usage {
            usage_view(ui, p, u);
        }
        if !run.session_id.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Mac で `claude --resume {}` を実行すると、この実行の続きを見られます",
                    run.session_id
                ))
                .size(11.0)
                .color(p.weak),
            );
        }
        if !run.summary.trim().is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new("Claude のまとめ")
                    .size(12.5)
                    .strong()
                    .color(p.strong),
            );
            ui.add(egui::Label::new(RichText::new(&run.summary).size(12.5).color(p.text)).wrap());
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(
            RichText::new(format!("ログ（{} 行）", run.log.len()))
                .size(12.5)
                .color(p.weak),
        )
        .id_salt(("dev-log", run.id))
        .default_open(is_active(run.status))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .stick_to_bottom(true)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let start = run.log.len().saturating_sub(LOG_LINES);
                    for line in &run.log[start..] {
                        let (prefix, color) = match line.kind {
                            DevLogKind::Text => ("", p.text),
                            DevLogKind::Tool => ("▸ ", p.weak),
                            DevLogKind::Info => ("ℹ ", p.accent),
                            DevLogKind::Error => ("⚠ ", p.error),
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{prefix}{}", line.text))
                                    .size(11.5)
                                    .color(color),
                            )
                            .wrap(),
                        );
                    }
                });
        });
    });
}

fn usage_view(ui: &mut egui::Ui, p: &Palette, u: &ClaudeUsage) {
    let total = u.input_tokens + u.output_tokens + u.cache_read_tokens + u.cache_creation_tokens;
    ui.add_space(4.0);
    ui.label(
        RichText::new("この実行で使ったトークン")
            .size(12.5)
            .strong()
            .color(p.strong),
    );
    ui.label(
        RichText::new(format!(
            "合計 {} トークン（入力 {}・キャッシュ読込 {}・キャッシュ作成 {}・出力 {}）",
            group(total),
            group(u.input_tokens),
            group(u.cache_read_tokens),
            group(u.cache_creation_tokens),
            group(u.output_tokens)
        ))
        .size(12.5)
        .color(p.text),
    );
    ui.label(
        RichText::new(format!(
            "{} ターン・{:.1} 分・API 料金に換算すると約 ${:.2}（サブスクリプションでは利用枠から引かれ、請求はされません）",
            u.turns,
            u.duration_ms as f64 / 60_000.0,
            u.cost_usd
        ))
        .size(11.5)
        .color(p.weak),
    );
}

/// 3 桁ごとにカンマを入れる。
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn issues_view(
    shared: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
    issues: Option<&[DevIssue]>,
    busy: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("開いている Issue")
                .size(13.0)
                .strong()
                .color(p.strong),
        );
        if !busy && theme::subtle_button(ui, "↻ 読み直す").clicked() {
            load_issues(shared, ctx);
        }
    });
    let Some(issues) = issues else {
        return;
    };
    if issues.is_empty() {
        ui.label(
            RichText::new("開いている Issue はありません")
                .size(12.5)
                .color(p.weak),
        );
        return;
    }
    for issue in issues {
        let mut checked = shared.borrow().dev.selected.contains(&issue.number);
        ui.horizontal_wrapped(|ui| {
            let enabled = issue.excluded.is_none();
            let label = format!("#{} {}", issue.number, issue.title);
            let r = ui.add_enabled(enabled, egui::Checkbox::new(&mut checked, label));
            if r.changed() {
                let mut s = shared.borrow_mut();
                let sel = &mut s.dev.selected;
                if checked && sel.len() < MAX_DEV_ISSUES {
                    sel.insert(issue.number);
                } else {
                    sel.remove(&issue.number);
                }
            }
            if let Some(why) = &issue.excluded {
                ui.label(RichText::new(why).size(11.0).color(p.weak));
            }
        });
    }
    let n = shared.borrow().dev.selected.len();
    ui.add_space(6.0);
    ui.label(
        RichText::new(format!("{MAX_DEV_ISSUES} 件まで選べます。Mac の Claude Code が番号の小さい順に 1 件ずつ実装し、PR とコメントを作ります。"))
            .size(11.5)
            .color(p.weak),
    );
    let label = if n == 0 {
        "実装を始める".to_string()
    } else {
        format!("実装を始める（{n} 件）")
    };
    if theme::primary_button(ui, &label, n > 0 && !busy).clicked() {
        start(shared, ctx);
    }
}
