//! AI の作業の記録（#127）: だれが動かしても同じ形で残し、「作業台」に描く。
//!
//! - 記録（[`RunEntry`]）は、サーバーが実際にした・受けた操作だけ。進んでいるふりはしない
//! - 台の姿（[`stage`]）は記録と時刻だけから決まる

use serde::{Deserialize, Serialize};

/// 1 回の作業に残す記録の数（超えたら、終わりの知らせだけを残す）
pub const MAX_RUN_ENTRIES: usize = 600;
/// 記録 1 つに残す文の長さ
pub const MAX_RUN_TEXT: usize = 600;
/// 台で動かすとき、待ち時間をこの長さまでに縮める（ミリ秒）
pub const PACE_GAP_MS: u32 = 700;
/// 一度に書かれたものも、この間を空けて順に見せる（ミリ秒）
pub const PACE_STEP_MS: u32 = 110;

/// この Mac の AI・Copilot の名前（記録と下書きに出す）
pub const LOCAL_AI: &str = "この Mac の AI";
pub const COPILOT_AI: &str = "GitHub Copilot";
/// 台でまとめて動かすとき、全部がこの時間に収まるようにする（ミリ秒）
pub const PACE_TOTAL_MS: u32 = 12_000;
/// 外の AI から、この間なにも来なければ、ほかの画面の隅の知らせを消す（秒）
pub const NOTICE_QUIET_SECS: i64 = 20;
/// 外の AI から、この間なにも来なければ、動いていないとみなす（秒）
pub const OUTSIDE_QUIET_SECS: i64 = 180;

/// したこと 1 つ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    Plan {
        columns: Vec<String>,
    },
    /// 新しい論文を探している
    Searching {
        query: String,
    },
    Paper {
        key: String,
        title: String,
    },
    Skip {
        key: String,
        title: String,
        reason: String,
    },
    Reading {
        key: String,
    },
    /// 表の 1 マス。`sure` は、引用が原文と合ったか
    Cell {
        paper: String,
        column: String,
        value: String,
        sure: bool,
    },
    Conclusion {
        text: String,
    },
    /// 系統図・論文グラフを書いた
    Chart {
        what: String,
        title: String,
    },
    /// ほかの処理が終わるのを待っている
    Waiting,
    /// 仕上がって、利用者の確認を待っている
    Ready,
    Stopped,
    Failed {
        message: String,
    },
}

fn clip(s: &str) -> String {
    let s = crate::normalize_whitespace(s);
    if s.chars().count() <= MAX_RUN_TEXT {
        return s;
    }
    format!("{}…", s.chars().take(MAX_RUN_TEXT).collect::<String>())
}

fn clip_lines(s: &str) -> String {
    let lines: Vec<String> = s.lines().map(crate::normalize_whitespace).collect();
    let text = lines.join("\n");
    let text = text.trim();
    if text.chars().count() <= MAX_RUN_TEXT {
        return text.to_string();
    }
    format!("{}…", text.chars().take(MAX_RUN_TEXT).collect::<String>())
}

impl RunEvent {
    /// 文を短くする（AI やほかの人が書いた文が入るため）。
    pub fn clipped(&self) -> Self {
        match self {
            Self::Plan { columns } => Self::Plan {
                columns: columns.iter().take(20).map(|c| clip(c)).collect(),
            },
            Self::Searching { query } => Self::Searching { query: clip(query) },
            Self::Paper { key, title } => Self::Paper {
                key: clip(key),
                title: clip(title),
            },
            Self::Skip { key, title, reason } => Self::Skip {
                key: clip(key),
                title: clip(title),
                reason: clip(reason),
            },
            Self::Reading { key } => Self::Reading { key: clip(key) },
            Self::Cell {
                paper,
                column,
                value,
                sure,
            } => Self::Cell {
                paper: clip(paper),
                column: clip(column),
                value: clip(value),
                sure: *sure,
            },
            // 見出しと本文を分けられるように、改行を残す
            Self::Conclusion { text } => Self::Conclusion {
                text: clip_lines(text),
            },
            Self::Chart { what, title } => Self::Chart {
                what: clip(what),
                title: clip(title),
            },
            Self::Failed { message } => Self::Failed {
                message: clip(message),
            },
            Self::Waiting | Self::Ready | Self::Stopped => self.clone(),
        }
    }

    pub fn ends(&self) -> bool {
        matches!(self, Self::Ready | Self::Stopped | Self::Failed { .. })
    }
}

/// 記録 1 つ（`at` は始めてからのミリ秒）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEntry {
    pub at: u32,
    pub event: RunEvent,
}

/// 1 回の作業。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentRun {
    pub id: i64,
    pub sheaf_id: i64,
    /// だれが動いたか（この Mac の AI・Copilot・エージェントが名乗った名前）
    pub ai: String,
    pub started_at: i64,
    pub entries: Vec<RunEntry>,
}

impl AgentRun {
    pub fn ended(&self) -> bool {
        self.entries.last().is_some_and(|e| e.event.ends())
    }

    /// いま動いているか。サーバーの中の AI は終わりを必ず知らせるが、外の AI は黙っていなくなることがある。
    pub fn live(&self, now: i64) -> bool {
        let last = self.started_at + self.entries.last().map_or(0, |e| i64::from(e.at / 1_000));
        !self.ended() && (self.inside() || now - last < OUTSIDE_QUIET_SECS)
    }

    /// いま手を動かしているか（隅の知らせを出すか）。
    pub fn acting(&self, now: i64) -> bool {
        let last = self.started_at + self.entries.last().map_or(0, |e| i64::from(e.at / 1_000));
        self.live(now) && (self.inside() || now - last < NOTICE_QUIET_SECS)
    }

    /// サーバーの中で動く AI か（1 つの Sheaf で同時に 1 つだけ動かす）。
    pub fn inside(&self) -> bool {
        self.ai == LOCAL_AI || self.ai == COPILOT_AI
    }

    /// 記録を足す。上限を超えたら、終わりの知らせだけを足す。
    pub fn push(&mut self, at: u32, event: RunEvent) {
        if self.entries.len() < MAX_RUN_ENTRIES || event.ends() {
            self.entries.push(RunEntry {
                at,
                event: event.clipped(),
            });
        }
    }
}

/// だれに頼むか。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    /// この Mac の LLM（文書は外に出ない）
    #[default]
    Local,
    /// 本人の GitHub Copilot（任せた内容が GitHub に送られる）
    Copilot,
}

/// `POST /api/sheaves/{id}/runs` の body。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunStart {
    pub engine: Engine,
    pub task: crate::sheaf_prompt::SheafTask,
    /// 外に送る内容を見て、承認した（Copilot では要る）
    pub consent: bool,
}

/// `GET /api/agent/copilot`: このサーバーで使えるか・自分のものを登録したか。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopilotAccount {
    pub available: bool,
    pub registered: bool,
}

/// `PUT /api/agent/copilot` の body。
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct CopilotToken {
    pub token: String,
}

/// `GET /api/sheaves/{id}/runs`（新しい順）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunsResponse {
    pub runs: Vec<AgentRun>,
}

/// AI が最後に動いた時刻（`GET /api/agent/seen`。名前は AI の自己申告）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSeen {
    pub ai: String,
    /// UNIX 秒
    pub at: i64,
}

/// 台に出す結論の長さ
pub const MAX_LEAD_CHARS: usize = 160;

/// Markdown の結論から、台に出す書き出しを取り出す（見出しと記号を除いた最初の段落。長ければ文の終わりで切る）。
pub fn lead(markdown: &str) -> String {
    let heading = |l: &&str| l.starts_with('#');
    let lines = || markdown.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines()
        .find(|l| !heading(l))
        .or_else(|| lines().next())
        .unwrap_or("");
    // リンクは文字だけを残す
    let mut plain = String::new();
    let mut rest = first;
    while let Some((before, after)) = rest.split_once('[') {
        plain.push_str(before);
        let link = after
            .split_once("](")
            .and_then(|(label, tail)| Some((label, tail.split_once(')')?.1)));
        match link {
            Some((label, tail)) => {
                plain.push_str(label);
                rest = tail;
            }
            None => {
                plain.push('[');
                rest = after;
            }
        }
    }
    plain.push_str(rest);
    let plain = crate::normalize_whitespace(&plain.replace(['#', '*', '`'], ""));
    if plain.chars().count() <= MAX_LEAD_CHARS {
        return plain;
    }
    let head: String = plain.chars().take(MAX_LEAD_CHARS).collect();
    match head.rfind('。') {
        Some(i) => head[..i + '。'.len_utf8()].to_string(),
        None => format!(
            "{}…",
            head.chars().take(MAX_LEAD_CHARS - 1).collect::<String>()
        ),
    }
}

// ───────────── 台の姿 ─────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PaperState {
    #[default]
    Found,
    Reading,
    Read,
    Skipped,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StagePaper {
    pub key: String,
    pub title: String,
    pub state: PaperState,
    /// 見送った理由
    pub reason: String,
    /// 台に出た時刻
    pub at: u32,
    /// 読み始めた時刻
    pub read_at: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageCell {
    pub row: usize,
    pub col: usize,
    pub value: String,
    pub sure: bool,
    pub at: u32,
}

/// ある時刻の作業台。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stage {
    pub columns: Vec<String>,
    pub papers: Vec<StagePaper>,
    pub cells: Vec<StageCell>,
    pub conclusion: String,
    pub conclusion_at: u32,
    /// いましていること（1 文）
    pub now: String,
    pub ended: bool,
    /// 仕上がって終わった（止めた・失敗したのではない）
    pub ready: bool,
}

impl Stage {
    /// 比べる表に並べる論文（`papers` の番号つき。見送ったものは除く）。
    pub fn lanes(&self) -> impl Iterator<Item = (usize, &StagePaper)> {
        self.papers
            .iter()
            .enumerate()
            .filter(|(_, p)| p.state != PaperState::Skipped)
    }

    pub fn skipped(&self) -> impl Iterator<Item = &StagePaper> {
        self.papers
            .iter()
            .filter(|p| p.state == PaperState::Skipped)
    }

    /// 読み終えた数・使う論文の数。
    pub fn progress(&self) -> (usize, usize) {
        let done = |p: &StagePaper| p.read_at.is_some() && p.state != PaperState::Reading;
        self.lanes()
            .fold((0, 0), |(d, n), (_, p)| (d + usize::from(done(p)), n + 1))
    }

    fn paper(&mut self, key: &str, title: &str, at: u32) -> usize {
        if let Some(i) = self.papers.iter().position(|p| p.key == key) {
            if !title.is_empty() {
                self.papers[i].title = title.to_string();
            }
            return i;
        }
        let title = if title.is_empty() { key } else { title };
        self.papers.push(StagePaper {
            key: key.to_string(),
            title: title.to_string(),
            at,
            ..Default::default()
        });
        self.papers.len() - 1
    }

    fn column(&mut self, name: &str) -> usize {
        if let Some(i) = self.columns.iter().position(|c| c == name) {
            return i;
        }
        self.columns.push(name.to_string());
        self.columns.len() - 1
    }

    /// 読んでいた論文を、読み終えたことにする。
    fn close_reading(&mut self) {
        for p in &mut self.papers {
            if p.state == PaperState::Reading {
                p.state = PaperState::Read;
            }
        }
    }

    fn apply(&mut self, at: u32, event: &RunEvent) {
        match event {
            RunEvent::Plan { columns } => {
                for c in columns {
                    self.column(c);
                }
                self.now = "問いから、比べる項目を決めました".into();
            }
            RunEvent::Searching { query } => {
                self.now = format!("「{query}」で論文を探しています");
            }
            RunEvent::Paper { key, title } => {
                let i = self.paper(key, title, at);
                self.papers[i].state = PaperState::Found;
                self.now = format!("「{}」を使います", self.papers[i].title);
            }
            RunEvent::Skip { key, title, reason } => {
                let i = self.paper(key, title, at);
                self.papers[i].state = PaperState::Skipped;
                self.papers[i].reason = reason.clone();
                self.now = format!("「{}」は見送ります: {reason}", self.papers[i].title);
            }
            RunEvent::Reading { key } => {
                self.close_reading();
                let i = self.paper(key, "", at);
                self.papers[i].state = PaperState::Reading;
                self.papers[i].read_at.get_or_insert(at);
                self.now = format!("「{}」を読んでいます", self.papers[i].title);
            }
            RunEvent::Cell {
                paper,
                column,
                value,
                sure,
            } => {
                let (row, col) = (self.paper(paper, "", at), self.column(column));
                if self.papers[row].state != PaperState::Reading {
                    self.close_reading();
                }
                self.papers[row].read_at.get_or_insert(at);
                self.cells.retain(|c| (c.row, c.col) != (row, col));
                self.cells.push(StageCell {
                    row,
                    col,
                    value: value.clone(),
                    sure: *sure,
                    at,
                });
                self.now = format!("「{}」の{column}を書きました", self.papers[row].title);
            }
            RunEvent::Conclusion { text } => {
                self.close_reading();
                self.conclusion = text.clone();
                self.conclusion_at = at;
                self.now = "結論の下書きを書きました".into();
            }
            RunEvent::Chart { what, title } => {
                self.close_reading();
                self.now = format!("{what}「{title}」を書きました");
            }
            RunEvent::Waiting => self.now = "ほかの処理が終わるのを待っています".into(),
            RunEvent::Ready => {
                self.close_reading();
                self.now = "仕上がりました。中身を見て、反映するか決めてください".into();
            }
            RunEvent::Stopped => {
                self.close_reading();
                self.now = "止めました。そこまでの下書きは残っています".into();
            }
            RunEvent::Failed { message } => {
                self.close_reading();
                self.now = format!("途中で止まりました: {message}");
            }
        }
        self.ended = event.ends();
        self.ready = matches!(event, RunEvent::Ready);
    }
}

/// `t` ミリ秒の時点の台。
pub fn stage(entries: &[RunEntry], t: u32) -> Stage {
    let mut s = Stage::default();
    for e in entries.iter().take_while(|e| e.at <= t) {
        s.apply(e.at, &e.event);
    }
    s
}

/// 台で動かすための記録（長い待ちを縮め、同時に来たものは少しずつずらす）。
pub fn paced(entries: &[RunEntry]) -> Vec<RunEntry> {
    let mut out: Vec<RunEntry> = Vec::with_capacity(entries.len());
    let mut before = 0;
    let mut now = 0;
    for e in entries {
        let gap = e.at.saturating_sub(before).min(PACE_GAP_MS);
        now += if out.is_empty() {
            0
        } else {
            gap.max(PACE_STEP_MS)
        };
        before = e.at;
        out.push(RunEntry {
            at: now,
            event: e.event.clone(),
        });
    }
    // まとめて書かれたものは、早送りにする
    let total = out.last().map_or(0, |e| e.at);
    if total > PACE_TOTAL_MS {
        for e in &mut out {
            e.at = (u64::from(e.at) * u64::from(PACE_TOTAL_MS) / u64::from(total)) as u32;
        }
    }
    out
}

#[cfg(test)]
#[path = "agent_run_tests.rs"]
mod tests;
