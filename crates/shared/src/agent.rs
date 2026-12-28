//! ブラウザーの AI エージェント（WebMCP）との約束: 何を渡してよいか・一時停止・調査の記録。
//!
//! エージェントは社外のサービスのことがある。渡す範囲は利用者が選び（既定は題名だけ）、管理者が上限を決める。
//! 判定はサーバーで行う（画面のスクリプトだけに任せない）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ai_import::ImportPaper;
use crate::governance::Secrecy;

/// 1 回に確かめられる論文の数
pub const MAX_CHECK_PAPERS: usize = 100;
/// 見送った論文を 1 つの調査に残せる数
pub const MAX_SKIPPED: usize = 200;
pub const MAX_REASON_CHARS: usize = 500;
pub const MAX_RESEARCH_SUMMARY_CHARS: usize = 4_000;

/// エージェントに渡してよい範囲。後ろほど広い。
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "lowercase")]
pub enum AgentScope {
    /// 題名・著者・タグ
    #[default]
    Titles,
    /// 要点・質問の答え・用語集も
    Summaries,
    /// 本文の抜粋・選んでいる文も
    Excerpts,
}

impl AgentScope {
    pub const ALL: [Self; 3] = [Self::Titles, Self::Summaries, Self::Excerpts];

    pub fn label(self) -> &'static str {
        match self {
            Self::Titles => "題名だけ",
            Self::Summaries => "要点まで",
            Self::Excerpts => "本文の抜粋まで",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Titles => "題名・著者・タグ・論文グラフを渡します",
            Self::Summaries => "要点カード・ライブラリへの質問の答え・用語集も渡します",
            Self::Excerpts => "答えの根拠になった本文の抜粋と、選んでいる文も渡します",
        }
    }
}

/// 利用者の設定。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AgentPrefs {
    pub scope: AgentScope,
    /// 一時停止（ツールは残るが、呼ばれても断る）
    pub paused: bool,
}

/// 管理者の決まり。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AgentPolicy {
    /// このサーバーで使えるようにするか
    pub enabled: bool,
    /// 利用者が選べる範囲の上限
    pub max_scope: AgentScope,
}

impl Default for AgentPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            max_scope: AgentScope::Excerpts,
        }
    }
}

/// `GET /api/agent/settings` の応答。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentSettings {
    pub prefs: AgentPrefs,
    pub policy: AgentPolicy,
}

impl AgentSettings {
    /// 効いている範囲（利用者の設定と、管理者の上限の狭いほう）。
    pub fn scope(&self) -> AgentScope {
        self.prefs.scope.min(self.policy.max_scope)
    }
}

/// ツール 1 つ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentTool {
    pub name: &'static str,
    /// 画面・記録に出す短い名前
    pub label: &'static str,
    pub description: &'static str,
    /// 使うのに要る範囲
    pub needs: AgentScope,
}

const fn tool(
    name: &'static str,
    label: &'static str,
    description: &'static str,
    needs: AgentScope,
) -> AgentTool {
    AgentTool {
        name,
        label,
        description,
        needs,
    }
}

/// WebMCP に見せるツール（assets/webmcp.js と同じ名前。テストで確かめる）。
pub const AGENT_TOOLS: &[AgentTool] = &[
    tool(
        "yomu_search_my_library",
        "論文を探す",
        "マイライブラリの論文を語で探す",
        AgentScope::Titles,
    ),
    tool(
        "yomu_check_papers",
        "持っているか確かめる",
        "論文を持っているか、前に見送ったかを確かめる",
        AgentScope::Titles,
    ),
    tool(
        "yomu_list_trees",
        "ツリーの一覧",
        "論文グラフのツリーの一覧",
        AgentScope::Titles,
    ),
    tool(
        "yomu_get_tree",
        "ツリーを読む",
        "論文グラフのツリーの論文（ID・題名・親）",
        AgentScope::Titles,
    ),
    tool(
        "yomu_current_reading",
        "読んでいる論文",
        "いま読んでいる論文と、選んでいる文",
        AgentScope::Titles,
    ),
    tool(
        "yomu_ask_library",
        "ライブラリに質問",
        "手元の論文と PDF から、根拠つきで答える",
        AgentScope::Summaries,
    ),
    tool(
        "yomu_get_card",
        "要点を読む",
        "論文の要点カード（目的・手法・結果・限界）",
        AgentScope::Summaries,
    ),
    tool(
        "yomu_get_glossary",
        "用語集を読む",
        "決まった訳語",
        AgentScope::Summaries,
    ),
    tool(
        "yomu_lineage_spec",
        "系統図の書き方",
        "系統図の XML の書き方とひな形",
        AgentScope::Titles,
    ),
    tool(
        "yomu_import_papers",
        "論文を取り込む",
        "調べた論文をマイライブラリに取り込み、調査の記録に残す（利用者が選んでから）",
        AgentScope::Titles,
    ),
    tool(
        "yomu_create_lineage",
        "系統図を作る",
        "系統図の XML から系統図を作る（利用者が確かめてから）",
        AgentScope::Titles,
    ),
    tool(
        "yomu_draft_comment",
        "コメントの下書き",
        "読んでいる論文の抄読会に、コメントの下書きを入れる（送るのは利用者）",
        AgentScope::Titles,
    ),
];

pub fn agent_tool(name: &str) -> Option<&'static AgentTool> {
    AGENT_TOOLS.iter().find(|t| t.name == name)
}

/// ツールを使ってよいか（だめなら、エージェントと利用者に見せる理由）。
pub fn check_tool(name: &str, s: &AgentSettings) -> Result<&'static AgentTool, String> {
    let tool = agent_tool(name).ok_or_else(|| format!("ツール {name} はありません"))?;
    if !s.policy.enabled {
        return Err("このサーバーでは、AI エージェントとの連携を使えません".into());
    }
    if s.prefs.paused {
        return Err("利用者が AI エージェントを一時停止しています".into());
    }
    if s.scope() < tool.needs {
        return Err(format!(
            "渡してよい範囲が「{}」なので使えません。「{}」に変えると使えます（利用者が Yomu の画面で変えます）",
            s.scope().label(),
            tool.needs.label()
        ));
    }
    Ok(tool)
}

/// エージェントに渡してよい区分か（社外秘・極秘は、題名も渡さない）。
pub fn may_hand_over(level: Option<Secrecy>) -> bool {
    level.is_none_or(|l| l < Secrecy::Confidential)
}

/// `POST /api/agent/call` の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AgentCall {
    pub tool: String,
    #[serde(default)]
    pub args: Value,
    /// エージェントが名乗った名前（確かめられない）
    #[serde(default)]
    pub ai: String,
}

/// ツールの結果。`passed` は渡したものの短い説明（画面と操作の記録に出す）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AgentReply {
    pub result: Value,
    pub passed: String,
}

/// エージェントの名前（空なら「名乗りなし」。1 行にして短くする）。
pub fn agent_name(ai: &str) -> String {
    let name = crate::normalize_whitespace(&ai.replace(char::is_control, " "));
    if name.is_empty() {
        return "名乗りなし".into();
    }
    name.chars()
        .take(crate::ai_import::MAX_AI_NAME_CHARS)
        .collect()
}

/// 渡した題名の短い説明（「3 件: A、B、C」。多ければ先頭だけ）。
pub fn passed_titles(titles: &[String]) -> String {
    const SHOWN: usize = 3;
    if titles.is_empty() {
        return "0 件".into();
    }
    let head: Vec<&str> = titles.iter().take(SHOWN).map(String::as_str).collect();
    let more = if titles.len() > SHOWN { " ほか" } else { "" };
    format!("{} 件: {}{more}", titles.len(), head.join("、"))
}

// ───────────── 調査の記録 ─────────────

/// 候補の論文をどうしたか。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// 取り込んだ
    #[default]
    Adopted,
    /// エージェントが見送った
    SkippedByAi,
    /// 利用者が確認の画面で外した
    SkippedByUser,
    /// 前から持っていた（見送りには数えない）
    Owned,
}

impl Decision {
    pub const ALL: [Self; 4] = [
        Self::Adopted,
        Self::SkippedByAi,
        Self::SkippedByUser,
        Self::Owned,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adopted => "adopted",
            Self::SkippedByAi => "skipped_by_ai",
            Self::SkippedByUser => "skipped_by_user",
            Self::Owned => "owned",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Adopted => "採用",
            Self::SkippedByAi => "AI が見送り",
            Self::SkippedByUser => "自分が見送り",
            Self::Owned => "持っている",
        }
    }
}

/// 見送った論文。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SkippedPaper {
    pub id: String,
    pub title: String,
    /// 見送った理由（書いたのは、外した人）
    pub reason: String,
    /// 利用者が外した論文を、エージェントが勧めた理由
    pub ai_reason: String,
    /// 利用者が外したか（false ならエージェント）
    pub by_user: bool,
}

/// `POST /api/agent/research` の body: 調査を始める。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ResearchStart {
    pub ai: String,
    pub purpose: String,
    pub summary: String,
    pub skipped: Vec<SkippedPaper>,
}

/// `POST /api/agent/research/{id}/paper` の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ResearchPaper {
    pub paper: ImportPaper,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResearchItem {
    pub key: String,
    pub title: String,
    pub decision: Decision,
    pub reason: String,
    /// 利用者が外した論文を、エージェントが勧めた理由
    #[serde(default)]
    pub ai_reason: String,
}

impl ResearchItem {
    /// 画面と報告に出す理由（利用者の理由のあとに、エージェントの理由を分けて添える）。
    pub fn reason_text(&self) -> String {
        match (self.reason.as_str(), self.ai_reason.as_str()) {
            (r, "") => r.to_string(),
            ("", a) => format!("AI の理由: {a}"),
            (r, a) => format!("{r}（AI の理由: {a}）"),
        }
    }
}

/// `POST /api/agent/research` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResearchStarted {
    pub id: i64,
    /// 候補のうち前から持っている論文（エージェントに伝えてよいものだけ。版なしの ID）
    pub owned: Vec<String>,
}

/// 調査 1 つ。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Research {
    pub id: i64,
    pub ai: String,
    pub purpose: String,
    pub summary: String,
    pub created_at: i64,
    /// 取り込みを元に戻した時刻（戻していなければ 0）
    pub undone_at: i64,
    /// 作った系統図（番号と題名）
    pub lineage: Option<(i64, String)>,
    pub items: Vec<ResearchItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResearchList {
    pub items: Vec<Research>,
}

/// 元に戻した結果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UndoResult {
    /// マイライブラリから外した数
    pub removed: u32,
    /// 前からあった・あとで書き換えたので残した数
    pub kept: u32,
}

/// 調査を 1 枚の Markdown にする（報告・特許調査の証跡に貼る）。`time` は時刻を読める形にする関数。
pub fn research_markdown(r: &Research, time: impl Fn(i64) -> String) -> String {
    let cell = |s: &str| crate::normalize_whitespace(s).replace('|', "\\|");
    let count = |d: Decision| r.items.iter().filter(|i| i.decision == d).count();
    let mut out = format!(
        "# {}\n\n- 調べた AI: {}\n- 日時: {}\n- 採用 {} 件・見送り {} 件\n",
        crate::normalize_whitespace(&r.purpose),
        r.ai,
        time(r.created_at),
        count(Decision::Adopted),
        count(Decision::SkippedByAi) + count(Decision::SkippedByUser),
    );
    let owned = count(Decision::Owned);
    if owned > 0 {
        // 見送りの数のすぐ後ろに添える
        out.truncate(out.trim_end().len());
        out.push_str(&format!("・持っている {owned} 件\n"));
    }
    if let Some((_, title)) = &r.lineage {
        out.push_str(&format!("- 系統図: {title}\n"));
    }
    if r.undone_at > 0 {
        out.push_str(&format!(
            "- 取り込みを元に戻した日時: {}\n",
            time(r.undone_at)
        ));
    }
    if !r.summary.trim().is_empty() {
        out.push_str(&format!("\n## まとめ\n\n{}\n", r.summary.trim()));
    }
    out.push_str("\n## 候補の論文\n\n| 判断 | 題名 | 理由 | ID |\n|---|---|---|---|\n");
    for i in &r.items {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            i.decision.label(),
            cell(&i.title),
            cell(&i.reason_text()),
            i.key
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(scope: AgentScope, max: AgentScope) -> AgentSettings {
        AgentSettings {
            prefs: AgentPrefs {
                scope,
                paused: false,
            },
            policy: AgentPolicy {
                enabled: true,
                max_scope: max,
            },
        }
    }

    #[test]
    fn only_titles_are_handed_over_by_default() {
        let s = AgentSettings::default();
        assert_eq!(s.scope(), AgentScope::Titles);
        assert!(check_tool("yomu_search_my_library", &s).is_ok());
        let e = check_tool("yomu_ask_library", &s).unwrap_err();
        assert!(e.contains("要点まで"), "{e}");
    }

    #[test]
    fn the_admin_limit_wins_over_the_user_setting() {
        let s = settings(AgentScope::Excerpts, AgentScope::Summaries);
        assert_eq!(s.scope(), AgentScope::Summaries);
        let s = settings(AgentScope::Titles, AgentScope::Excerpts);
        assert_eq!(s.scope(), AgentScope::Titles);
    }

    #[test]
    fn paused_or_disabled_refuses_every_tool() {
        let mut s = settings(AgentScope::Excerpts, AgentScope::Excerpts);
        s.prefs.paused = true;
        let mut off = settings(AgentScope::Excerpts, AgentScope::Excerpts);
        off.policy.enabled = false;
        for t in AGENT_TOOLS {
            assert!(check_tool(t.name, &s).unwrap_err().contains("一時停止"));
            assert!(check_tool(t.name, &off).is_err());
        }
        assert!(check_tool("yomu_delete_everything", &AgentSettings::default()).is_err());
    }

    #[test]
    fn confidential_papers_are_never_handed_over() {
        assert!(may_hand_over(None));
        assert!(may_hand_over(Some(Secrecy::Internal)));
        assert!(!may_hand_over(Some(Secrecy::Confidential)));
        assert!(!may_hand_over(Some(Secrecy::Secret)));
    }

    #[test]
    fn names_and_titles_are_short_single_lines() {
        assert_eq!(agent_name(" Claude\nCode "), "Claude Code");
        assert_eq!(agent_name(""), "名乗りなし");
        assert!(agent_name(&"x".repeat(500)).chars().count() <= 40);
        assert_eq!(passed_titles(&[]), "0 件");
        let t: Vec<String> = (1..=5).map(|i| format!("P{i}")).collect();
        assert_eq!(passed_titles(&t), "5 件: P1、P2、P3 ほか");
        assert_eq!(passed_titles(&t[..2]), "2 件: P1、P2");
    }

    #[test]
    fn the_report_lists_adopted_and_skipped_with_reasons() {
        let r = Research {
            ai: "Claude".into(),
            purpose: "固体電解質".into(),
            summary: "硫化物系が有望".into(),
            created_at: 5,
            lineage: Some((3, "系譜".into())),
            items: vec![
                ResearchItem {
                    key: "2301.00001".into(),
                    title: "A | B".into(),
                    decision: Decision::Adopted,
                    reason: "伝導度が\n高い".into(),
                    ..Default::default()
                },
                ResearchItem {
                    title: "C".into(),
                    decision: Decision::SkippedByUser,
                    reason: "範囲外".into(),
                    ai_reason: "原典".into(),
                    ..Default::default()
                },
                ResearchItem {
                    title: "D".into(),
                    decision: Decision::Owned,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let md = research_markdown(&r, |t| format!("t{t}"));
        assert!(md.starts_with("# 固体電解質\n"));
        assert!(md.contains("t5") && md.contains("Claude") && md.contains("硫化物系が有望"));
        // 表が崩れないよう、縦棒と改行を直す
        assert!(
            md.contains("| 採用 | A \\| B | 伝導度が 高い | 2301.00001 |"),
            "{md}"
        );
        assert!(
            md.contains("| 自分が見送り | C | 範囲外（AI の理由: 原典） |"),
            "{md}"
        );
        assert!(md.contains("見送り 1 件・持っている 1 件"), "{md}");
        assert!(md.contains("系譜"));
    }

    #[test]
    fn the_browser_bridge_registers_every_tool_named_here() {
        let js = include_str!("../../web/assets/webmcp.js");
        for t in AGENT_TOOLS {
            assert!(
                js.contains(&format!("\"{}\"", t.name)),
                "webmcp.js に {} が無い",
                t.name
            );
        }
        // 画面の「要る範囲」も、ここと同じ
        let core = include_str!("../../web/assets/agent_core.js");
        for t in AGENT_TOOLS.iter().filter(|t| t.needs > AgentScope::Titles) {
            let scope = serde_json::to_string(&t.needs).unwrap();
            assert!(core.contains(&format!("{}: {scope}", t.name)), "{}", t.name);
        }
    }
}
