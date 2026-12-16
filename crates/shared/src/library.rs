//! 論文ライブラリ（全画面の検索・管理ページ）の API の型と、論文の親子ツリーの計算。
//!
//! - `GET /api/library` … ツリーと自動サーチ論文
//! - `PUT /api/library` … ツリーに入れる・親を変える / `DELETE /api/library?paper_id=` … ツリーから外す
//! - `POST /api/library/queries` … 1 つの文章から LLM が検索キーワードを作る
//! - `POST /api/library/auto-search` … ツリーの末端の論文から関連論文を探す（自動サーチ論文）
//! - `POST /api/library/investigate` … 論文の概要を LLM が読み、関連度・要点・関連の理由をまとめる（自動調査）

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::SearchItem;

/// ツリーに入れられる論文の数（1 人あたり）
pub const MAX_LIBRARY_NODES: usize = 500;
/// 検索の文章（プロンプト）の最大の長さ（文字数）
pub const MAX_LIBRARY_PROMPT_CHARS: usize = 500;
/// LLM が作る検索キーワードの数の上限
pub const MAX_LIBRARY_QUERIES: usize = 4;
/// 1 つの論文から出す自動サーチ論文の数の上限
pub const MAX_AUTO_SEARCH_RESULTS: usize = 10;
/// 調査のテーマ（検索の文章や親の論文）の最大の長さ（文字数）
pub const MAX_INVESTIGATE_TOPIC_CHARS: usize = 1_500;
/// 調査で LLM に読ませる概要の最大の長さ（文字数）
pub const MAX_INVESTIGATE_SUMMARY_CHARS: usize = 3_000;
/// 「関連度の高い論文を調査」を 1 回押したときに調べる数
pub const INVESTIGATE_BATCH: usize = 5;

/// ツリーの 1 件（論文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryNode {
    /// 版なしの arXiv ID
    pub paper_id: String,
    /// 親の論文（None ならいちばん上）
    #[serde(default)]
    pub parent_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    /// 概要（自動サーチで使う。分からなければ空で、自動サーチのときにサーバーが arXiv から取る）
    #[serde(default)]
    pub summary: String,
    pub added_at: i64,
}

/// 自動調査の結果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Investigation {
    /// テーマとの関連度（1〜5。5 が最も高い）
    pub relevance: u8,
    /// 論文の要点（日本語）
    pub points: String,
    /// テーマと関連する理由（日本語）
    pub reason: String,
}

/// 自動サーチ論文（ツリーの論文から探した関連論文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoSuggestion {
    /// 探したもとの論文（ツリーの論文）
    pub parent_id: String,
    pub item: SearchItem,
    /// 見つけた検索キーワード
    pub query: String,
    #[serde(default)]
    pub investigation: Option<Investigation>,
}

/// `GET /api/library` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryResponse {
    pub nodes: Vec<LibraryNode>,
    pub suggestions: Vec<AutoSuggestion>,
    /// 見ているツリー（#100）。0 は自分の「マイツリー」
    #[serde(default)]
    pub tree_id: i64,
    /// ほかの人が共有したツリーを見ている（読むだけ）
    #[serde(default)]
    pub read_only: bool,
    /// 共有されたツリーの持ち主の名前
    #[serde(default)]
    pub owner: String,
}

/// 自分の「マイツリー」の番号（今までの論文グラフ。名前を変えず、共有もしない）
pub const DEFAULT_TREE_ID: i64 = 0;
pub const DEFAULT_TREE_NAME: &str = "マイツリー";
/// 1 人が作れるツリーの数と、名前の長さの上限（文字数）
pub const MAX_TREES: usize = 30;
pub const MAX_TREE_NAME_CHARS: usize = 40;

/// ツリー 1 つ（#100）。プロジェクトのように名前を付けて、論文グラフを分けて整理する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeInfo {
    pub id: i64,
    pub name: String,
    /// 持ち主の名前（自分のものなら自分）
    pub owner: String,
    pub mine: bool,
    /// メンバーに共有している
    pub shared: bool,
    /// 共有の範囲のグループ（空なら全員。共有していなければ意味は無い）
    #[serde(default)]
    pub groups: Vec<i64>,
    #[serde(default)]
    pub group_names: Vec<String>,
    /// 論文の数
    pub count: u32,
}

/// `GET /api/library/trees` の応答（自分のツリーと、自分に共有されたツリー）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreesResponse {
    pub trees: Vec<TreeInfo>,
}

/// `POST /api/library/trees/{id}` の body（指定したものだけ変える）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeUpdate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub shared: Option<bool>,
    /// 共有の範囲のグループ（空なら全員）
    #[serde(default)]
    pub groups: Option<Vec<i64>>,
}

/// `POST /api/library/trees` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreePut {
    pub name: String,
}

/// `POST /api/library/move` の body: 論文とその下の論文を別のツリーへ移す（親から離れていちばん上になる）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveRequest {
    pub paper_id: String,
    pub tree_id: i64,
}

/// `GET /api/library?tree=` のクエリ。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryQuery {
    #[serde(default)]
    pub tree: Option<i64>,
}

/// ツリーの名前を整える（空・長すぎ・制御文字は Err）。
pub fn normalize_tree_name(s: &str) -> Result<String, String> {
    if s.chars().any(char::is_control) {
        return Err("ツリーの名前に使えない文字があります".into());
    }
    let name = crate::normalize_whitespace(s);
    if name.is_empty() {
        return Err("ツリーの名前を入れてください".into());
    }
    if name.chars().count() > MAX_TREE_NAME_CHARS {
        return Err(format!("ツリーの名前は {MAX_TREE_NAME_CHARS} 文字までです"));
    }
    Ok(name)
}

/// `PUT /api/library` の body。すでにツリーにあれば親を変える（題名なども新しいものにする）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPut {
    pub paper_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub summary: String,
    /// いちばん上に入れるツリー（#100。親があれば親のツリーになる。0 は自分の「マイツリー」）
    #[serde(default)]
    pub tree_id: i64,
}

/// `DELETE /api/library` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryDeleteQuery {
    pub paper_id: String,
}

/// `POST /api/library/queries` の body。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueriesRequest {
    pub prompt: String,
}

/// `POST /api/library/queries` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueriesResponse {
    pub queries: Vec<String>,
}

/// `POST /api/library/auto-search` の body。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoSearchRequest {
    pub paper_id: String,
}

/// `POST /api/library/auto-search` の応答（その論文の自動サーチ論文と、使った検索キーワード）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoSearchResponse {
    pub queries: Vec<String>,
    pub suggestions: Vec<AutoSuggestion>,
}

/// `POST /api/library/investigate` の body。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvestigateRequest {
    /// 調べる論文
    pub item: SearchItem,
    /// 何との関連を調べるか（検索の文章）。`parent_id` を指定したときは空でよい（親の論文の題名と概要を使う）
    #[serde(default)]
    pub topic: String,
    /// 自動サーチ論文を調べるときの、もとの論文（結果を自動サーチ論文に保存する）
    #[serde(default)]
    pub parent_id: Option<String>,
}

/// ツリーで、各論文の深さと表示の順（親のすぐ下に子、子は入れた順）。
/// 親がツリーに無い論文（親を外したあとなど）はいちばん上に出す。
pub fn tree_order(nodes: &[LibraryNode]) -> Vec<(usize, usize)> {
    let ids: HashSet<&str> = nodes.iter().map(|n| n.paper_id.as_str()).collect();
    let mut children: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        let parent = n
            .parent_id
            .as_deref()
            .filter(|p| ids.contains(p) && *p != n.paper_id);
        children.entry(parent).or_default().push(i);
    }
    for list in children.values_mut() {
        list.sort_by_key(|&i| (nodes[i].added_at, i));
    }
    let mut out = Vec::with_capacity(nodes.len());
    let mut seen = vec![false; nodes.len()];
    let mut stack: Vec<(usize, usize)> = children
        .get(&None)
        .map(|l| l.iter().rev().map(|&i| (i, 0)).collect())
        .unwrap_or_default();
    while let Some((i, depth)) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        out.push((i, depth));
        if let Some(list) = children.get(&Some(nodes[i].paper_id.as_str())) {
            stack.extend(list.iter().rev().map(|&c| (c, depth + 1)));
        }
    }
    // 輪になっていて上から辿れないもの（本来は起きない）も落とさずに出す
    for (i, s) in seen.iter().enumerate() {
        if !s {
            out.push((i, 0));
        }
    }
    out
}

/// `id` の子孫（自分を含む）。親を変えるときに、自分の下へは動かせないようにするのに使う。
pub fn descendants(nodes: &[LibraryNode], id: &str) -> HashSet<String> {
    let mut out = HashSet::from([id.to_string()]);
    loop {
        let before = out.len();
        for n in nodes {
            if let Some(p) = &n.parent_id
                && out.contains(p)
            {
                out.insert(n.paper_id.clone());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// 版を除いた arXiv ID（`2301.12345v2` → `2301.12345`）。arXiv ID でなければ None。
pub fn arxiv_base_id(id: &str) -> Option<&str> {
    let id = id.trim();
    let base = match id.rsplit_once('v') {
        Some((b, v)) if !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()) => b,
        _ => id,
    };
    crate::is_arxiv_id(base).then_some(base)
}

/// 入力（arXiv の URL・`arXiv:` 付きの ID・ID だけ）から、版を除いた arXiv ID を取り出す。
/// URL は arxiv.org（www. も）の abs・pdf・html だけを認める（ほかのホストや一覧のページは None）。
pub fn arxiv_id_in_input(input: &str) -> Option<String> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    let rest = ["https://", "http://", ""].iter().find_map(|scheme| {
        let l = lower.strip_prefix(scheme)?;
        ["www.arxiv.org/", "arxiv.org/"]
            .iter()
            .find_map(|host| l.strip_prefix(host))
            .map(|r| &s[s.len() - r.len()..])
    });
    let id = match rest {
        Some(path) => {
            let path = path.split(['?', '#']).next().unwrap_or("");
            let (kind, id) = path.split_once('/')?;
            if !matches!(kind, "abs" | "pdf" | "html") {
                return None;
            }
            id.trim_end_matches('/').trim_end_matches(".pdf")
        }
        None if lower.starts_with("arxiv:") => &s[6..],
        None => s,
    };
    arxiv_base_id(id).map(str::to_string)
}

/// 論文ライブラリの「論文を探す」に入れたもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    /// arXiv の URL・ID（その論文 1 本を結果に出す。版なしの ID）
    Arxiv(String),
    /// ほかの論文の URL（bioRxiv など。検索せずにそのまま開く）
    OpenUrl(String),
    /// 文章（AI が検索キーワードを作って探す）
    Text,
}

pub fn classify_prompt(prompt: &str) -> PromptKind {
    if let Some(id) = arxiv_id_in_input(prompt) {
        return PromptKind::Arxiv(id);
    }
    match crate::paper_url_from_input(prompt) {
        Some(url) => PromptKind::OpenUrl(url),
        None => PromptKind::Text,
    }
}

/// 子を持たない論文（自動サーチを出す末端）か。
pub fn is_leaf(nodes: &[LibraryNode], id: &str) -> bool {
    !nodes.iter().any(|n| n.parent_id.as_deref() == Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>, at: i64) -> LibraryNode {
        LibraryNode {
            paper_id: id.into(),
            parent_id: parent.map(Into::into),
            title: id.into(),
            authors: vec![],
            summary: String::new(),
            added_at: at,
        }
    }

    #[test]
    fn tree_order_puts_children_under_parents() {
        let nodes = vec![
            node("c", Some("a"), 3),
            node("a", None, 1),
            node("b", None, 2),
            node("d", Some("c"), 4),
            node("e", Some("a"), 5),
            // 親がツリーに無い
            node("f", Some("zz"), 6),
        ];
        let order: Vec<(&str, usize)> = tree_order(&nodes)
            .into_iter()
            .map(|(i, d)| (nodes[i].paper_id.as_str(), d))
            .collect();
        assert_eq!(
            order,
            vec![("a", 0), ("c", 1), ("d", 2), ("e", 1), ("b", 0), ("f", 0)]
        );
    }

    #[test]
    fn arxiv_ids_from_urls_and_ids() {
        for (input, want) in [
            ("https://arxiv.org/abs/2511.14148", "2511.14148"),
            ("https://arxiv.org/abs/2511.14148v2", "2511.14148"),
            (
                "  https://www.arxiv.org/pdf/2511.14148v1.pdf ",
                "2511.14148",
            ),
            ("https://arxiv.org/pdf/2511.14148", "2511.14148"),
            ("https://arxiv.org/html/2511.14148v3", "2511.14148"),
            ("http://arxiv.org/abs/1706.03762?context=cs", "1706.03762"),
            ("arxiv.org/abs/1706.03762#S3", "1706.03762"),
            ("arXiv:1706.03762v5", "1706.03762"),
            ("1706.03762", "1706.03762"),
            ("https://arxiv.org/abs/hep-th/9901001v1", "hep-th/9901001"),
        ] {
            assert_eq!(arxiv_id_in_input(input).as_deref(), Some(want), "{input}");
        }
    }

    #[test]
    fn prompts_are_classified() {
        assert_eq!(
            classify_prompt("https://arxiv.org/abs/2511.14148v2"),
            PromptKind::Arxiv("2511.14148".into())
        );
        assert_eq!(
            classify_prompt("2511.14148"),
            PromptKind::Arxiv("2511.14148".into())
        );
        // bioRxiv などは検索せず、そのまま開く
        assert_eq!(
            classify_prompt("https://www.biorxiv.org/content/10.1101/2024.01.15.575123v1"),
            PromptKind::OpenUrl(
                "https://www.biorxiv.org/content/10.1101/2024.01.15.575123v1".into()
            )
        );
        assert_eq!(
            classify_prompt("拡散モデルで分子を生成する研究"),
            PromptKind::Text
        );
    }

    #[test]
    fn non_arxiv_inputs_have_no_id() {
        for input in [
            "diffusion models for molecules",
            "https://www.biorxiv.org/content/10.1101/2024.01.15.575123v1",
            "https://evil.example/abs/1706.03762",
            "https://arxiv.org.evil.example/abs/1706.03762",
            "https://arxiv.org/list/cs.CL/recent",
            "",
        ] {
            assert_eq!(arxiv_id_in_input(input), None, "{input}");
        }
    }

    #[test]
    fn base_ids() {
        assert_eq!(arxiv_base_id("2301.12345v2"), Some("2301.12345"));
        assert_eq!(arxiv_base_id("1706.03762"), Some("1706.03762"));
        assert_eq!(arxiv_base_id("hep-th/9901001v1"), Some("hep-th/9901001"));
        assert_eq!(arxiv_base_id("pdf-3"), None);
    }

    #[test]
    fn tree_order_keeps_cycles() {
        let nodes = vec![node("a", Some("b"), 1), node("b", Some("a"), 2)];
        assert_eq!(tree_order(&nodes).len(), 2);
    }

    #[test]
    fn descendants_and_leaves() {
        let nodes = vec![
            node("a", None, 1),
            node("b", Some("a"), 2),
            node("c", Some("b"), 3),
            node("d", None, 4),
        ];
        let d = descendants(&nodes, "a");
        assert_eq!(d.len(), 3);
        assert!(d.contains("c") && !d.contains("d"));
        assert!(is_leaf(&nodes, "c"));
        assert!(is_leaf(&nodes, "d"));
        assert!(!is_leaf(&nodes, "a"));
    }

    #[test]
    fn tree_names_are_trimmed_and_bounded() {
        assert_eq!(
            normalize_tree_name("  3D  プリンター ").unwrap(),
            "3D プリンター"
        );
        assert!(normalize_tree_name(" ").is_err());
        assert!(normalize_tree_name("a\u{7}b").is_err());
        assert!(normalize_tree_name(&"あ".repeat(MAX_TREE_NAME_CHARS)).is_ok());
        assert!(normalize_tree_name(&"あ".repeat(MAX_TREE_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn old_clients_without_tree_fields_still_parse() {
        let put: LibraryPut =
            serde_json::from_str(r#"{"paper_id":"2301.00001","title":"T"}"#).unwrap();
        assert_eq!(put.tree_id, DEFAULT_TREE_ID);
        let r: LibraryResponse = serde_json::from_str(r#"{"nodes":[],"suggestions":[]}"#).unwrap();
        assert!(!r.read_only);
    }
}
