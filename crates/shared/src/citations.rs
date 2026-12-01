//! 論文ライブラリの「引用グラフ」: 論文の参考文献（`GET /api/library/citations`）の型と、
//! 中心の論文から引用をたどったグラフの組み立て・配置。
//!
//! グラフは中心の論文を真ん中に置き、引用している論文をその周りに円く並べる。
//! 引用している論文の「引用を生成」を押すと、その論文の参考文献を取り出して、さらに外側へ広げる。
//! 同じ arXiv の論文は 1 つの点にまとめ、2 本目からの線は「ほかの論文からも引用されている」ことを表す。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::normalize_whitespace;

/// 1 つの論文から取り出す参考文献の上限
pub const MAX_CITATIONS: usize = 300;
/// 参考文献 1 件の文字列の上限（文字数）
pub const MAX_CITATION_TEXT_CHARS: usize = 500;
/// グラフに出す点の上限（これを超えた分は出さない）
pub const MAX_GRAPH_NODES: usize = 1_500;

/// 参考文献の 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitedPaper {
    /// 論文の中の番号・略記（`[12]`、`Vaswani et al. (2017)` など。無ければ空）
    #[serde(default)]
    pub label: String,
    /// 題名（書式から確かに分かったときだけ）
    #[serde(default)]
    pub title: Option<String>,
    /// 版なしの arXiv ID（参考文献に書かれていたときだけ）
    #[serde(default)]
    pub arxiv_id: Option<String>,
    /// 参考文献の文字列（著者・題名・掲載先）
    #[serde(default)]
    pub text: String,
}

/// `GET /api/library/citations` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CitationsQuery {
    pub paper_id: String,
}

/// `GET /api/library/citations` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationsResponse {
    /// 版なしの arXiv ID
    pub paper_id: String,
    pub title: String,
    pub citations: Vec<CitedPaper>,
}

/// グラフの 1 点（論文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    /// 点を区別するキー（arXiv の論文は版なしの ID、ID の分からない参考文献は `<引用元のキー>#<番号>`）
    pub key: String,
    pub arxiv_id: Option<String>,
    /// 表示する題名（題名が分からなければ参考文献の文字列の頭）
    pub title: String,
    pub label: String,
    pub text: String,
    /// 中心からの段数（中心は 0）
    pub depth: usize,
}

/// 中心の論文から引用をたどったグラフ。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CitationGraph {
    pub nodes: Vec<GraphNode>,
    /// 引用の線（引用している論文 → 引用されている論文）。点をまとめた分の線も含む
    pub edges: Vec<(usize, usize)>,
    /// 配置に使う木（各点の、最初に見つけた引用先）
    pub children: Vec<Vec<usize>>,
    /// 点の上限で出さなかった参考文献があるか
    pub truncated: bool,
}

/// 表示用の題名の長さの上限（文字数）
const MAX_NODE_TITLE_CHARS: usize = 160;

/// 中心の論文 `root_id` から、参考文献を取り出し済みの論文（`expanded`）をたどってグラフを作る。
/// `root_title` は中心の論文の参考文献をまだ取り出していないときの題名。
pub fn build_graph(
    root_id: &str,
    root_title: &str,
    expanded: &HashMap<String, CitationsResponse>,
) -> CitationGraph {
    let root_title = expanded
        .get(root_id)
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or(root_title);
    let mut g = CitationGraph {
        nodes: vec![GraphNode {
            key: root_id.to_string(),
            arxiv_id: Some(root_id.to_string()),
            title: if root_title.is_empty() {
                root_id.to_string()
            } else {
                root_title.to_string()
            },
            label: String::new(),
            text: String::new(),
            depth: 0,
        }],
        edges: Vec::new(),
        children: vec![Vec::new()],
        truncated: false,
    };
    let mut index: HashMap<String, usize> = HashMap::from([(root_id.to_string(), 0)]);
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();
    // 幅優先でたどる（中心に近い論文の参考文献から並べる）
    let mut cursor = 0;
    while cursor < g.nodes.len() {
        let from = cursor;
        cursor += 1;
        let Some(cites) = g.nodes[from]
            .arxiv_id
            .as_deref()
            .and_then(|id| expanded.get(id))
        else {
            continue;
        };
        let from_key = g.nodes[from].key.clone();
        let depth = g.nodes[from].depth + 1;
        for (i, c) in cites.citations.iter().enumerate() {
            let key = c
                .arxiv_id
                .clone()
                .unwrap_or_else(|| format!("{from_key}#{i}"));
            if let Some(&to) = index.get(&key) {
                if to != from && seen_edges.insert((from, to)) {
                    g.edges.push((from, to));
                }
                continue;
            }
            if g.nodes.len() >= MAX_GRAPH_NODES {
                g.truncated = true;
                continue;
            }
            let to = g.nodes.len();
            g.nodes.push(GraphNode {
                key: key.clone(),
                arxiv_id: c.arxiv_id.clone(),
                title: node_title(c),
                label: c.label.clone(),
                text: c.text.clone(),
                depth,
            });
            g.children.push(Vec::new());
            g.children[from].push(to);
            g.edges.push((from, to));
            seen_edges.insert((from, to));
            index.insert(key, to);
        }
    }
    g
}

fn node_title(c: &CitedPaper) -> String {
    let t = c
        .title
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(&c.text);
    let t = if t.is_empty() {
        c.arxiv_id.as_deref().unwrap_or(&c.label)
    } else {
        t
    };
    t.chars().take(MAX_NODE_TITLE_CHARS).collect()
}

/// 配置の目安（論理ピクセル）
/// 隣り合う点の間隔の最小
const NODE_SPACING: f32 = 34.0;
/// 中心から 1 段目の円の半径の最小
const FIRST_RING: f32 = 170.0;
/// 段と段の間隔の最小
const RING_STEP: f32 = 150.0;
/// 段と段の間隔の最大（点の多い段でも、外へ広がりすぎないように）
const MAX_RING_STEP: f32 = 1_800.0;

/// 木（`children`、0 が中心）を、中心から外へ同心円に並べる（放射状の木の配置）。
///
/// 各点には、その下の末端の数に比例した角度の範囲を割り当て、子はその範囲の中に並べる。
/// 引用を広げた論文の下の点は、その論文の外側の扇の中に出る。
/// 各段の半径は、その段でいちばん狭い点の間隔が `NODE_SPACING` 以上になるように決める。
/// 戻り値は各点の (x, y)。中心は (0, 0)。
pub fn radial_layout(children: &[Vec<usize>]) -> Vec<(f32, f32)> {
    let n = children.len();
    let mut pos = vec![(0.0_f32, 0.0_f32); n];
    if n <= 1 {
        return pos;
    }
    // 木の順（親が先）と深さ
    let mut order = Vec::with_capacity(n);
    let mut depth = vec![usize::MAX; n];
    depth[0] = 0;
    order.push(0);
    let mut i = 0;
    while i < order.len() {
        let v = order[i];
        i += 1;
        for &c in &children[v] {
            if c < n && depth[c] == usize::MAX {
                depth[c] = depth[v] + 1;
                order.push(c);
            }
        }
    }
    // 末端の数（その下の点が広がる幅）
    let mut weight = vec![1.0_f32; n];
    for &v in order.iter().rev() {
        let w: f32 = children[v]
            .iter()
            .filter(|&&c| c < n && depth[c] == depth[v] + 1)
            .map(|&c| weight[c])
            .sum();
        if w > 0.0 {
            weight[v] = w;
        }
    }
    // 角度の範囲
    let tau = std::f32::consts::TAU;
    let mut span = vec![(0.0_f32, tau); n];
    for &v in &order {
        let kids: Vec<usize> = children[v]
            .iter()
            .copied()
            .filter(|&c| c < n && depth[c] == depth[v] + 1)
            .collect();
        let total: f32 = kids.iter().map(|&c| weight[c]).sum();
        if total <= 0.0 {
            continue;
        }
        let (a0, a1) = span[v];
        let mut a = a0;
        for c in kids {
            let w = (a1 - a0) * weight[c] / total;
            span[c] = (a, a + w);
            a += w;
        }
    }
    // 段ごとの半径
    let max_depth = order.iter().map(|&v| depth[v]).max().unwrap_or(0);
    let mut narrowest = vec![tau; max_depth + 1];
    for &v in &order {
        let (a0, a1) = span[v];
        let d = depth[v];
        narrowest[d] = narrowest[d].min((a1 - a0).max(1e-4));
    }
    let mut radius = vec![0.0_f32; max_depth + 1];
    for d in 1..=max_depth {
        let min = if d == 1 {
            FIRST_RING
        } else {
            radius[d - 1] + RING_STEP
        };
        let need = NODE_SPACING / narrowest[d];
        radius[d] = need.clamp(min, radius[d - 1] + MAX_RING_STEP.max(min - radius[d - 1]));
    }
    for &v in order.iter().skip(1) {
        let (a0, a1) = span[v];
        // 上（12 時）から時計回りに並べる
        let a = (a0 + a1) / 2.0 - std::f32::consts::FRAC_PI_2;
        let r = radius[depth[v]];
        pos[v] = (r * a.cos(), r * a.sin());
    }
    pos
}

/// 2 つの題名が同じ論文を指すか（大文字小文字・記号・空白の違いは無視する）。
/// 参考文献の題名で arXiv を検索したとき、結果が同じ論文かを確かめるのに使う。
pub fn same_title(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> String {
        normalize_whitespace(s)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (a, b) = (norm(a), norm(b));
    a.chars().count() >= 8 && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cite(id: Option<&str>, title: &str) -> CitedPaper {
        CitedPaper {
            label: String::new(),
            title: Some(title.into()),
            arxiv_id: id.map(Into::into),
            text: format!("A. Author. {title}. 2020."),
        }
    }

    fn resp(id: &str, cites: Vec<CitedPaper>) -> CitationsResponse {
        CitationsResponse {
            paper_id: id.into(),
            title: format!("Paper {id}"),
            citations: cites,
        }
    }

    #[test]
    fn graph_before_expanding_has_only_the_root() {
        let g = build_graph("2509.19480", "OmniVLA", &HashMap::new());
        assert_eq!(g.nodes.len(), 1);
        assert_eq!(g.nodes[0].title, "OmniVLA");
        assert!(g.edges.is_empty());
    }

    #[test]
    fn graph_expands_and_merges_shared_citations() {
        let mut ex = HashMap::new();
        ex.insert(
            "1111.00001".to_string(),
            resp(
                "1111.00001",
                vec![
                    cite(Some("2222.00002"), "Paper B title"),
                    cite(None, "A book without arXiv id"),
                    cite(Some("3333.00003"), "Paper C title"),
                ],
            ),
        );
        ex.insert(
            "2222.00002".to_string(),
            resp(
                "2222.00002",
                vec![
                    // C は中心からも引用されている → 同じ点にまとめて線だけ足す
                    cite(Some("3333.00003"), "Paper C title"),
                    cite(Some("4444.00004"), "Paper D title"),
                    // 中心を引用し返している
                    cite(Some("1111.00001"), "Root"),
                ],
            ),
        );
        let g = build_graph("1111.00001", "", &ex);
        let keys: Vec<&str> = g.nodes.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "1111.00001",
                "2222.00002",
                "1111.00001#1",
                "3333.00003",
                "4444.00004"
            ]
        );
        assert_eq!(g.nodes[0].title, "Paper 1111.00001");
        assert_eq!(g.nodes[4].depth, 2);
        assert_eq!(g.children[0], vec![1, 2, 3]);
        assert_eq!(g.children[1], vec![4]);
        assert!(g.edges.contains(&(1, 3)));
        assert!(g.edges.contains(&(1, 0)));
        assert_eq!(g.edges.len(), 6);
        assert!(!g.truncated);
    }

    #[test]
    fn graph_stops_at_the_node_limit() {
        let many: Vec<CitedPaper> = (0..MAX_GRAPH_NODES + 10)
            .map(|i| cite(None, &format!("Title number {i}")))
            .collect();
        let ex = HashMap::from([("1111.00001".to_string(), resp("1111.00001", many))]);
        let g = build_graph("1111.00001", "", &ex);
        assert_eq!(g.nodes.len(), MAX_GRAPH_NODES);
        assert!(g.truncated);
    }

    #[test]
    fn layout_puts_rings_around_the_center() {
        // 0 → 1..=4、1 → 5..=7
        let children = vec![
            vec![1, 2, 3, 4],
            vec![5, 6, 7],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        ];
        let pos = radial_layout(&children);
        assert_eq!(pos[0], (0.0, 0.0));
        let r = |i: usize| (pos[i].0.powi(2) + pos[i].1.powi(2)).sqrt();
        for i in 1..=4 {
            assert!((r(i) - r(1)).abs() < 0.01, "1 段目は同じ円の上");
            assert!(r(i) >= FIRST_RING - 0.01);
        }
        for i in 5..=7 {
            assert!(r(i) >= r(1) + RING_STEP - 0.01, "2 段目は外側");
            // 親（1）の近くに出る
            let d = ((pos[i].0 - pos[1].0).powi(2) + (pos[i].1 - pos[1].1).powi(2)).sqrt();
            assert!(d < r(i));
        }
        assert!(pos.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
    }

    #[test]
    fn layout_spreads_many_nodes() {
        let n = 200;
        let mut children = vec![(1..n).collect::<Vec<_>>()];
        children.extend((1..n).map(|_| Vec::new()));
        let pos = radial_layout(&children);
        // 隣どうしが重ならない
        let d = ((pos[1].0 - pos[2].0).powi(2) + (pos[1].1 - pos[2].1).powi(2)).sqrt();
        assert!(d >= NODE_SPACING * 0.9, "{d}");
        assert_eq!(radial_layout(&[vec![]]), vec![(0.0, 0.0)]);
    }

    #[test]
    fn titles_match_loosely() {
        assert!(same_title(
            "Attention is All you Need",
            "Attention Is All You Need."
        ));
        assert!(same_title(
            "BERT: Pre-training of deep",
            "BERT Pre-Training of Deep"
        ));
        assert!(!same_title(
            "Attention is all you need",
            "Attention is not all"
        ));
        assert!(!same_title("abc", "ABC"));
    }
}
