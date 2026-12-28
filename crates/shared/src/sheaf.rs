//! Sheaf（#119）: 論文整理のまとまり。論文と、論文グラフのツリー・系統図を、いくつでも紐づけて 1 つの名前で管理する。
//!
//! - Sheaf は自分だけのもの。紐づけるだけなので、同じツリー・系統図を複数の Sheaf に入れてよく、
//!   Sheaf を消しても論文・ツリー・系統図は消えない
//! - 紐づけられるのは、自分が見られるツリー（「マイツリー」を含む）と系統図（共有されたものを含む）
//! - API: `GET`・`POST /api/sheaves`、`POST`・`DELETE /api/sheaves/{id}`

use serde::{Deserialize, Serialize};

use crate::agent::Research;
use crate::library::TreeInfo;
use crate::lineage::LineageInfo;
use crate::sheaf_body::{DraftState, QuoteCheck, SheafBody, SheafDraft};

/// 1 人が作れる Sheaf の数
pub const MAX_SHEAVES: usize = 100;
/// 1 つの Sheaf に紐づけられる数
pub const MAX_SHEAF_ITEMS: usize = 100;
/// 1 つの Sheaf に紐づけられる論文の数
pub const MAX_SHEAF_PAPERS: usize = 500;
/// 一度に紐づける・外す論文の数
pub const MAX_SHEAF_PAPERS_AT_ONCE: usize = 200;
pub const MAX_SHEAF_NAME_CHARS: usize = 60;
pub const MAX_SHEAF_NOTE_CHARS: usize = 500;

/// 紐づけるものの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SheafKind {
    /// 論文グラフのツリー（#100）
    Tree,
    /// 系統図
    Lineage,
}

impl SheafKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SheafKind::Tree => "tree",
            SheafKind::Lineage => "lineage",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [SheafKind::Tree, SheafKind::Lineage]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// 紐づけの相手（ツリーか系統図の番号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SheafItem {
    pub kind: SheafKind,
    pub id: i64,
}

/// 画面に出す、紐づけたもの。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheafEntry {
    pub kind: SheafKind,
    pub id: i64,
    pub title: String,
    pub owner: String,
    pub mine: bool,
    /// 論文の数
    pub papers: u32,
}

impl SheafEntry {
    pub fn item(&self) -> SheafItem {
        SheafItem {
            kind: self.kind,
            id: self.id,
        }
    }
}

/// 紐づけた論文・PDF・ネット記事。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafPaper {
    /// 版なしの論文 ID・`pdf:<共有キー>`・ネット記事の鍵（タグと同じ）
    pub key: String,
    pub title: String,
    pub authors: Vec<String>,
    /// ネット記事の URL（論文なら空）
    pub url: String,
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheafInfo {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// 紐づけた順。いま見られないもの（共有が止まったなど）は入らない
    pub items: Vec<SheafEntry>,
    /// 後から紐づけた順。いま見られない PDF は入らない
    #[serde(default)]
    pub papers: Vec<SheafPaper>,
    pub updated_at: i64,
    /// 自分のものか（false なら共有されたもの。読むだけ）
    #[serde(default = "yes")]
    pub mine: bool,
    #[serde(default)]
    pub owner: String,
    /// AI エージェントに任せるか
    #[serde(default)]
    pub ai: bool,
    #[serde(default)]
    pub shared: bool,
    /// 共有の範囲（空なら全員）
    #[serde(default)]
    pub groups: Vec<i64>,
    /// AI の下書きの状態（無ければ None）
    #[serde(default)]
    pub draft: Option<DraftMark>,
}

fn yes() -> bool {
    true
}

/// 下書きの状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DraftMark {
    /// AI が作業している
    Working,
    /// 確かめるのを待っている
    Ready,
    /// 直しを頼んだ（AI の番）
    Requested,
}

impl DraftMark {
    pub fn of(s: &DraftState) -> Self {
        if !s.request.is_empty() {
            Self::Requested
        } else if s.ready {
            Self::Ready
        } else {
            Self::Working
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "AI が作業中",
            Self::Ready => "下書きの確認待ち",
            Self::Requested => "直しを依頼中",
        }
    }
}

/// `GET /api/sheaves/{id}` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafDetail {
    pub id: i64,
    pub body: SheafBody,
    pub rev: i64,
    /// 社外秘の論文を含むので、結論などを出していない（共有された Sheaf だけ）
    pub withheld: bool,
    /// 社外秘の論文の鍵（持ち主の応答だけ。書き出しに印を付ける）
    pub secret: Vec<String>,
    pub draft: Option<DraftState>,
    /// 下書きの番号（反映するときに送り返す）
    pub seq: i64,
    /// 反映の履歴（新しい順）
    pub history: Vec<Research>,
}

/// `PUT /api/sheaves/{id}/body` の body。`rev` は見ていた中身の番号。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheafBodyPut {
    pub body: SheafBody,
    pub rev: i64,
}

/// `POST /api/sheaves/{id}/draft/apply` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftApply {
    /// 反映しない変更の印。None なら、利用者の手が入っている所を残す
    pub skip: Option<Vec<String>>,
    /// 見ていた下書きの番号（0 なら確かめない）
    pub seq: i64,
    /// 見ていた中身の番号（None なら確かめない）
    #[serde(default)]
    pub rev: Option<i64>,
}

/// 反映した結果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftApplied {
    pub research_id: i64,
    /// 入れた論文の数
    pub papers: usize,
    /// 残した（反映しなかった）変更の数
    pub skipped: usize,
    /// 取り込めなかった論文と理由
    pub failed: Vec<String>,
}

/// `POST /api/sheaves/{id}/draft/revise` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftRevise {
    pub request: String,
}

/// `POST /api/sheaves/{id}/draft/restore` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftRestore {
    pub revision: u32,
}

/// `POST /api/agent/draft` の body。AI が下書きに書く。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentDraftPut {
    pub sheaf_id: i64,
    /// 仕上がった（利用者の確認を待つ）
    pub finish: bool,
    pub draft: SheafDraft,
}

/// `POST /api/agent/draft` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentDraftReply {
    pub name: String,
    pub seq: i64,
    pub revision: u32,
    /// 入れなかったものと理由
    pub rejected: Vec<String>,
    /// 引用の照合の結果（抜粋を渡してよいときだけ）
    pub checks: Option<Vec<(String, String, QuoteCheck)>>,
    pub papers: usize,
    pub cells: usize,
    /// 画面に出す: 未確認の値の数、利用者の手が入っている所の数、変わる項目
    pub unverified: usize,
    pub conflicts: usize,
    pub changed: Vec<String>,
}

impl SheafInfo {
    /// この論文が入っているか（版が付いていても同じ論文とみなす）。
    pub fn has_paper(&self, key: &str) -> bool {
        let key = crate::library::arxiv_base_id(key).unwrap_or(key);
        self.papers.iter().any(|p| p.key == key)
    }
}

/// `GET /api/sheaves` の応答（最後に変えた順。書き換えたあとも、これを返す）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheavesResponse {
    pub sheaves: Vec<SheafInfo>,
}

/// `POST /api/sheaves` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheafPut {
    pub name: String,
    #[serde(default)]
    pub note: String,
}

/// `POST /api/sheaves/{id}` の body（指定したものだけ変える）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheafUpdate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// 紐づけるもの
    #[serde(default)]
    pub add: Vec<SheafItem>,
    /// 紐づけを外すもの
    #[serde(default)]
    pub remove: Vec<SheafItem>,
    /// 紐づける論文（マイライブラリにあれば、題名などはそちらを使う）
    #[serde(default)]
    pub add_papers: Vec<SheafPaper>,
    /// 外す論文の鍵
    #[serde(default)]
    pub remove_papers: Vec<String>,
    /// AI エージェントに任せるか
    #[serde(default)]
    pub ai: Option<bool>,
    /// 共有するか・範囲（空なら全員）
    #[serde(default)]
    pub shared: Option<bool>,
    #[serde(default)]
    pub groups: Option<Vec<i64>>,
}

/// 名前を整える（空・長すぎ・制御文字は Err）。
pub fn normalize_name(s: &str) -> Result<String, String> {
    if s.chars().any(char::is_control) {
        return Err("Sheaf の名前に使えない文字があります".into());
    }
    let name = crate::normalize_whitespace(s);
    if name.is_empty() {
        return Err("Sheaf の名前を入れてください".into());
    }
    if name.chars().count() > MAX_SHEAF_NAME_CHARS {
        return Err(format!(
            "Sheaf の名前は {MAX_SHEAF_NAME_CHARS} 文字までです"
        ));
    }
    Ok(name)
}

/// 説明を整える（改行は残す。長すぎは Err）。
pub fn normalize_note(s: &str) -> Result<String, String> {
    let note = s
        .replace("\r\n", "\n")
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n");
    let note = note.trim();
    if note.chars().any(|c| c.is_control() && c != '\n') {
        return Err("説明に使えない文字があります".into());
    }
    if note.chars().count() > MAX_SHEAF_NOTE_CHARS {
        return Err(format!("説明は {MAX_SHEAF_NOTE_CHARS} 文字までです"));
    }
    Ok(note.to_string())
}

/// 紐づけられるもの（見られるツリーと系統図）を、画面に出す形で並べる。
pub fn linkable(trees: &[TreeInfo], charts: &[LineageInfo]) -> Vec<SheafEntry> {
    let trees = trees.iter().map(|t| SheafEntry {
        kind: SheafKind::Tree,
        id: t.id,
        title: t.name.clone(),
        owner: t.owner.clone(),
        mine: t.mine,
        papers: t.count,
    });
    let charts = charts.iter().map(|c| SheafEntry {
        kind: SheafKind::Lineage,
        id: c.id,
        title: c.title.clone(),
        owner: c.owner.clone(),
        mine: c.mine,
        papers: c.papers,
    });
    trees.chain(charts).collect()
}

/// 紐づけの一覧を画面に出す形にする（紐づけた順。いま見られないものは出さない）。
pub fn resolve(items: &[SheafItem], linkable: &[SheafEntry]) -> Vec<SheafEntry> {
    items
        .iter()
        .filter_map(|i| linkable.iter().find(|e| e.item() == *i).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(id: i64, name: &str, mine: bool) -> TreeInfo {
        TreeInfo {
            id,
            name: name.into(),
            owner: "u".into(),
            mine,
            shared: !mine,
            groups: vec![],
            group_names: vec![],
            count: 3,
        }
    }

    fn chart(id: i64, title: &str) -> LineageInfo {
        LineageInfo {
            id,
            title: title.into(),
            owner: "u".into(),
            mine: true,
            shared: false,
            groups: vec![],
            group_names: vec![],
            papers: 7,
            updated_at: 0,
        }
    }

    #[test]
    fn names_are_trimmed_and_limited() {
        assert_eq!(normalize_name("  VLA  の 調査 ").unwrap(), "VLA の 調査");
        assert!(normalize_name("  ").is_err());
        assert!(normalize_name("a\nb").is_err());
        assert!(normalize_name(&"あ".repeat(MAX_SHEAF_NAME_CHARS)).is_ok());
        assert!(normalize_name(&"あ".repeat(MAX_SHEAF_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn notes_keep_line_breaks() {
        assert_eq!(
            normalize_note(" 1 行目\r\n2 行目 \n").unwrap(),
            "1 行目\n2 行目"
        );
        assert_eq!(normalize_note("").unwrap(), "");
        assert!(normalize_note(&"あ".repeat(MAX_SHEAF_NOTE_CHARS + 1)).is_err());
    }

    #[test]
    fn items_resolve_in_linked_order_and_skip_what_is_not_visible() {
        let all = linkable(
            &[tree(0, "マイツリー", true), tree(5, "班", false)],
            &[chart(5, "図")],
        );
        assert_eq!(all.len(), 3);
        let item = |kind, id| SheafItem { kind, id };
        // 番号が同じでも、ツリーと系統図は別のもの
        let got = resolve(
            &[
                item(SheafKind::Lineage, 5),
                item(SheafKind::Tree, 9),
                item(SheafKind::Tree, 5),
            ],
            &all,
        );
        let titles: Vec<&str> = got.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["図", "班"]);
        assert_eq!((got[0].papers, got[1].papers, got[1].mine), (7, 3, false));
    }

    #[test]
    fn kinds_round_trip() {
        for k in [SheafKind::Tree, SheafKind::Lineage] {
            assert_eq!(SheafKind::parse(k.as_str()), Some(k));
            assert_eq!(
                serde_json::to_string(&k).unwrap(),
                format!("\"{}\"", k.as_str())
            );
        }
        assert_eq!(SheafKind::parse("paper"), None);
    }
}
