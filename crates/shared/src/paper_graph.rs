//! 論文グラフ（#81）: 論文ツリー（保存した親子）と引用グラフ（参考文献）と自動サーチ論文を、1 つのグラフにまとめる。
//!
//! - 0 番は見えない「ハブ」。いちばん上の論文（親の無いツリーの論文・自分で加えた論文）をハブにつなぎ、
//!   配置（力学モデル）でばらばらの塊が流れないようにする。ハブとの線は描かない
//! - ツリーの親子は [`EdgeKind::Tree`]、参考文献は [`EdgeKind::Cite`]、自動サーチ論文は [`EdgeKind::Suggest`]
//! - 同じ arXiv の論文は 1 つの点にまとめる（ツリーの論文が引用されていれば、その点に引用の線を足す）
//! - 点の上限は `citations::MAX_GRAPH_NODES`

use std::collections::{HashMap, HashSet};

use crate::citations::{CitationsResponse, MAX_GRAPH_NODES};
use crate::library::{AutoSuggestion, LibraryNode, arxiv_base_id, tree_order};

/// 線の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    /// ハブとの線（描かない）
    Hub,
    /// 論文ツリーの親子（親 → 子）
    Tree,
    /// 引用（引用している論文 → 引用されている論文）
    Cite,
    /// 自動サーチ（もとの論文 → 見つけた論文）
    Suggest,
}

/// 点の種類。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    /// 見えないハブ（0 番）
    Hub,
    /// 論文ツリーの論文
    Tree,
    /// 自分で加えた論文（読んでいる論文など。ツリーには無い）
    Seed,
    /// 自動サーチ論文（`parent` はもとのツリーの論文）
    Suggestion { parent: String },
    /// 参考文献にだけ出てくる論文
    Cited,
}

/// グラフの 1 点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PNode {
    /// 点のキー（arXiv の論文は版なしの ID。ID の分からない参考文献は `<引用元>#<番号>`、
    /// ID の無い自動サーチ論文は `sugg:<もとの論文>#<番号>`）
    pub key: String,
    pub arxiv_id: Option<String>,
    pub title: String,
    /// 参考文献の番号・略記
    pub label: String,
    /// 参考文献の文字列
    pub text: String,
    pub kind: NodeKind,
}

/// 論文グラフ。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaperGraph {
    pub nodes: Vec<PNode>,
    pub edges: Vec<(usize, usize, EdgeKind)>,
    /// 配置の初めの位置を決める木（0 番のハブから）
    pub children: Vec<Vec<usize>>,
    /// 点の上限で出さなかったものがあるか
    pub truncated: bool,
}

impl PaperGraph {
    /// 配置（力学モデル）に渡す線（ハブとの線も含む）。
    pub fn layout_edges(&self) -> Vec<(usize, usize)> {
        self.edges.iter().map(|&(a, b, _)| (a, b)).collect()
    }

    /// キーの点の番号。
    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.key == key)
    }

    /// 点のつながっている点（ハブを除く）。
    pub fn neighbors(&self) -> Vec<Vec<usize>> {
        let mut out = vec![Vec::new(); self.nodes.len()];
        for &(a, b, kind) in &self.edges {
            if kind == EdgeKind::Hub {
                continue;
            }
            if !out[a].contains(&b) {
                out[a].push(b);
            }
            if !out[b].contains(&a) {
                out[b].push(a);
            }
        }
        out
    }
}

/// 組み立て中のグラフ（キーの引き・線の重なりの除き・上限）。
struct Builder {
    g: PaperGraph,
    index: HashMap<String, usize>,
    seen: HashSet<(usize, usize, EdgeKind)>,
}

impl Builder {
    /// 点を足す（あればその番号）。上限なら None。
    fn add(&mut self, node: PNode) -> Option<usize> {
        if let Some(&i) = self.index.get(&node.key) {
            return Some(i);
        }
        if self.g.nodes.len() >= MAX_GRAPH_NODES {
            self.g.truncated = true;
            return None;
        }
        let i = self.g.nodes.len();
        self.index.insert(node.key.clone(), i);
        self.g.nodes.push(node);
        self.g.children.push(Vec::new());
        Some(i)
    }

    /// 線を足す。`grow` なら配置の木でも `a` の下に置く（新しく足した点のとき）。
    fn link(&mut self, a: usize, b: usize, kind: EdgeKind, grow: bool) {
        if a == b || !self.seen.insert((a, b, kind)) {
            return;
        }
        self.g.edges.push((a, b, kind));
        if grow {
            self.g.children[a].push(b);
        }
    }
}

/// グラフを組み立てる。
///
/// - `tree`: 論文ツリーの論文、`suggestions`: 自動サーチ論文
/// - `seeds`: ツリーに無くても出す論文（ID, 題名）。読んでいる論文や、引用から「加えた」論文
/// - `expanded`: 参考文献を取り出した論文（キーは版なしの arXiv ID）
pub fn build_paper_graph(
    tree: &[LibraryNode],
    suggestions: &[AutoSuggestion],
    seeds: &[(String, String)],
    expanded: &HashMap<String, CitationsResponse>,
) -> PaperGraph {
    let mut b = Builder {
        g: PaperGraph::default(),
        index: HashMap::new(),
        seen: HashSet::new(),
    };
    b.add(PNode {
        key: String::new(),
        arxiv_id: None,
        title: String::new(),
        label: String::new(),
        text: String::new(),
        kind: NodeKind::Hub,
    });
    let paper = |key: &str, title: &str, kind: NodeKind| PNode {
        key: key.to_string(),
        arxiv_id: arxiv_base_id(key)
            .map(str::to_string)
            .or_else(|| (!key.contains('#') && !key.starts_with("sugg:")).then(|| key.to_string())),
        title: if title.is_empty() {
            key.to_string()
        } else {
            title.to_string()
        },
        label: String::new(),
        text: String::new(),
        kind,
    };
    // 論文ツリー（親が先に来る順）
    for (i, _) in tree_order(tree) {
        let n = &tree[i];
        let Some(me) = b.add(paper(&n.paper_id, &n.title, NodeKind::Tree)) else {
            continue;
        };
        let parent = n
            .parent_id
            .as_deref()
            .and_then(|p| b.index.get(p).copied())
            .filter(|&p| p != me && b.g.nodes[p].kind == NodeKind::Tree);
        match parent {
            Some(p) => b.link(p, me, EdgeKind::Tree, true),
            None => b.link(0, me, EdgeKind::Hub, true),
        }
    }
    // 自分で加えた論文
    for (id, title) in seeds {
        let id = arxiv_base_id(id).unwrap_or(id.trim());
        if id.is_empty() || b.index.contains_key(id) {
            continue;
        }
        if let Some(me) = b.add(paper(id, title, NodeKind::Seed)) {
            b.link(0, me, EdgeKind::Hub, true);
        }
    }
    // 自動サーチ論文（もとの論文がツリーにあるものだけ）
    for (k, sg) in suggestions.iter().enumerate() {
        let Some(&from) = b.index.get(sg.parent_id.as_str()) else {
            continue;
        };
        if b.g.nodes[from].kind != NodeKind::Tree {
            continue;
        }
        let id = arxiv_base_id(&sg.item.id).unwrap_or(sg.item.id.trim());
        let key = if id.is_empty() {
            format!("sugg:{}#{k}", sg.parent_id)
        } else {
            id.to_string()
        };
        let new = !b.index.contains_key(&key);
        let mut node = paper(
            &key,
            &sg.item.title,
            NodeKind::Suggestion {
                parent: sg.parent_id.clone(),
            },
        );
        if id.is_empty() {
            node.arxiv_id = None;
        }
        if let Some(to) = b.add(node) {
            b.link(from, to, EdgeKind::Suggest, new);
        }
    }
    // 参考文献（幅優先で外へ）
    let mut cursor = 1;
    while cursor < b.g.nodes.len() {
        let from = cursor;
        cursor += 1;
        let Some(cites) = b.g.nodes[from]
            .arxiv_id
            .as_deref()
            .and_then(|id| expanded.get(id))
        else {
            continue;
        };
        let from_key = b.g.nodes[from].key.clone();
        for (i, c) in cites.citations.iter().enumerate() {
            let key = c
                .arxiv_id
                .as_deref()
                .map(|a| arxiv_base_id(a).unwrap_or(a).to_string())
                .unwrap_or_else(|| format!("{from_key}#{i}"));
            let new = !b.index.contains_key(&key);
            let node = PNode {
                key: key.clone(),
                arxiv_id: c.arxiv_id.as_ref().map(|_| key.clone()),
                title: crate::citations::node_title(c),
                label: c.label.clone(),
                text: c.text.clone(),
                kind: NodeKind::Cited,
            };
            if let Some(to) = b.add(node) {
                b.link(from, to, EdgeKind::Cite, new);
            }
        }
    }
    b.g
}

/// 複数選び（#90）: `key` を選んでいなければ足し、選んでいれば外した新しい並び（選んだ順を保つ）。
pub fn toggle_pick(picks: &[String], key: &str) -> Vec<String> {
    if picks.iter().any(|k| k == key) {
        picks.iter().filter(|k| *k != key).cloned().collect()
    } else {
        picks.iter().cloned().chain([key.to_string()]).collect()
    }
}

/// 選んだ点（番号）どうしを結ぶ線（ハブとの線は除く）。選んだ点だけを画像にするときに使う。
pub fn picked_edges(graph: &PaperGraph, picked: &[usize]) -> Vec<(usize, usize, EdgeKind)> {
    let set: HashSet<usize> = picked.iter().copied().collect();
    graph
        .edges
        .iter()
        .copied()
        .filter(|&(a, b, kind)| kind != EdgeKind::Hub && set.contains(&a) && set.contains(&b))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SearchItem;
    use crate::citations::CitedPaper;

    fn node(id: &str, parent: Option<&str>, at: i64) -> LibraryNode {
        LibraryNode {
            paper_id: id.into(),
            parent_id: parent.map(Into::into),
            title: format!("T {id}"),
            authors: vec![],
            summary: String::new(),
            added_at: at,
        }
    }

    fn sugg(parent: &str, id: &str) -> AutoSuggestion {
        AutoSuggestion {
            parent_id: parent.into(),
            item: SearchItem {
                id: id.into(),
                title: format!("S {id}"),
                authors: vec![],
                summary: String::new(),
                published: String::new(),
                primary_category: String::new(),
                venue: String::new(),
                link: String::new(),
            },
            query: "q".into(),
            investigation: None,
        }
    }

    fn cites(id: &str, list: &[(Option<&str>, &str)]) -> (String, CitationsResponse) {
        (
            id.to_string(),
            CitationsResponse {
                paper_id: id.into(),
                title: format!("T {id}"),
                citations: list
                    .iter()
                    .map(|(aid, t)| CitedPaper {
                        label: String::new(),
                        title: Some(t.to_string()),
                        arxiv_id: aid.map(Into::into),
                        text: String::new(),
                    })
                    .collect(),
            },
        )
    }

    fn kinds(g: &PaperGraph, kind: EdgeKind) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = g
            .edges
            .iter()
            .filter(|e| e.2 == kind)
            .map(|&(a, b, _)| (g.nodes[a].key.clone(), g.nodes[b].key.clone()))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn empty_input_has_only_the_hub() {
        let g = build_paper_graph(&[], &[], &[], &HashMap::new());
        assert_eq!(g.nodes.len(), 1);
        assert_eq!(g.nodes[0].kind, NodeKind::Hub);
        assert!(g.edges.is_empty());
    }

    #[test]
    fn tree_roots_hang_from_the_hub_and_children_from_parents() {
        let tree = vec![
            node("1", None, 1),
            node("2", Some("1"), 2),
            node("3", None, 3),
        ];
        let g = build_paper_graph(&tree, &[], &[], &HashMap::new());
        assert_eq!(g.nodes.len(), 4);
        assert_eq!(kinds(&g, EdgeKind::Tree), vec![("1".into(), "2".into())]);
        let hub: Vec<String> = kinds(&g, EdgeKind::Hub)
            .into_iter()
            .map(|(_, b)| b)
            .collect();
        assert_eq!(hub, vec!["1".to_string(), "3".to_string()]);
        assert!(g.nodes[1..].iter().all(|n| n.kind == NodeKind::Tree));
        // 配置の木: ハブ → 1 → 2、ハブ → 3
        let one = g.index_of("1").unwrap();
        assert!(g.children[0].contains(&one));
        assert_eq!(g.children[one], vec![g.index_of("2").unwrap()]);
    }

    #[test]
    fn citations_merge_into_existing_tree_nodes() {
        let tree = vec![node("1", None, 1), node("2", Some("1"), 2)];
        let expanded = HashMap::from([cites(
            "1",
            &[(Some("2"), "T 2"), (Some("9"), "Nine"), (None, "No id")],
        )]);
        let g = build_paper_graph(&tree, &[], &[], &expanded);
        // 2 はツリーの点のまま（増やさない）、9 と ID の無い参考文献が足される
        assert_eq!(g.nodes.len(), 5);
        assert_eq!(
            kinds(&g, EdgeKind::Cite),
            vec![
                ("1".into(), "1#2".into()),
                ("1".into(), "2".into()),
                ("1".into(), "9".into())
            ]
        );
        let nine = &g.nodes[g.index_of("9").unwrap()];
        assert_eq!(
            (nine.kind.clone(), nine.title.as_str()),
            (NodeKind::Cited, "Nine")
        );
        // 引用から増えた論文は、配置の木で引用元の下
        assert!(g.children[g.index_of("1").unwrap()].contains(&g.index_of("9").unwrap()));
    }

    #[test]
    fn citations_of_cited_papers_expand_further_out() {
        let tree = vec![node("1", None, 1)];
        let expanded = HashMap::from([
            cites("1", &[(Some("9"), "Nine")]),
            cites("9", &[(Some("8"), "Eight"), (Some("1"), "T 1")]),
        ]);
        let g = build_paper_graph(&tree, &[], &[], &expanded);
        assert!(g.index_of("8").is_some());
        assert!(kinds(&g, EdgeKind::Cite).contains(&("9".into(), "1".into())));
    }

    #[test]
    fn suggestions_hang_from_their_tree_paper_and_merge_with_known_papers() {
        let tree = vec![node("1", None, 1), node("2", None, 2)];
        let sg = vec![
            sugg("1", "5"),
            sugg("1", "2"),
            sugg("1", ""),
            sugg("zz", "6"),
        ];
        let g = build_paper_graph(&tree, &sg, &[], &HashMap::new());
        let five = &g.nodes[g.index_of("5").unwrap()];
        assert_eq!(five.kind, NodeKind::Suggestion { parent: "1".into() });
        // ツリーにある 2 は増やさず線だけ、ID の無いものは別のキー、もとの論文がツリーに無いものは出さない
        assert_eq!(
            kinds(&g, EdgeKind::Suggest),
            vec![
                ("1".into(), "2".into()),
                ("1".into(), "5".into()),
                ("1".into(), "sugg:1#2".into())
            ]
        );
        assert!(g.index_of("6").is_none());
    }

    #[test]
    fn seeds_are_added_once_and_versions_are_dropped() {
        let tree = vec![node("1", None, 1)];
        let seeds = vec![
            ("2301.00001v2".to_string(), "Reading".to_string()),
            ("1".to_string(), "dup".to_string()),
            ("2301.00001".to_string(), "again".to_string()),
        ];
        let g = build_paper_graph(&tree, &[], &seeds, &HashMap::new());
        assert_eq!(g.nodes.len(), 3);
        let s = &g.nodes[g.index_of("2301.00001").unwrap()];
        assert_eq!(
            (s.kind.clone(), s.title.as_str()),
            (NodeKind::Seed, "Reading")
        );
        assert_eq!(g.nodes[g.index_of("1").unwrap()].kind, NodeKind::Tree);
    }

    #[test]
    fn graph_stops_at_the_node_limit() {
        let many: Vec<(Option<String>, String)> = (0..MAX_GRAPH_NODES + 10)
            .map(|i| (Some(format!("x{i}")), format!("P{i}")))
            .collect();
        let list: Vec<(Option<&str>, &str)> = many
            .iter()
            .map(|(a, t)| (a.as_deref(), t.as_str()))
            .collect();
        let expanded = HashMap::from([cites("1", &list)]);
        let g = build_paper_graph(&[node("1", None, 1)], &[], &[], &expanded);
        assert_eq!(g.nodes.len(), MAX_GRAPH_NODES);
        assert!(g.truncated);
    }

    #[test]
    fn helpers_expose_layout_edges_and_neighbors_without_the_hub() {
        let tree = vec![node("1", None, 1), node("2", Some("1"), 2)];
        let g = build_paper_graph(&tree, &[], &[], &HashMap::new());
        let (one, two) = (g.index_of("1").unwrap(), g.index_of("2").unwrap());
        let le = g.layout_edges();
        assert!(le.contains(&(0, one)) && le.contains(&(one, two)));
        let nb = g.neighbors();
        assert_eq!(nb[one], vec![two]);
        assert!(nb[0].is_empty());
        assert!(g.index_of("nope").is_none());
    }

    #[test]
    fn toggle_pick_adds_and_removes_keeping_order() {
        let a = toggle_pick(&[], "1");
        assert_eq!(a, vec!["1"]);
        let b = toggle_pick(&a, "2");
        assert_eq!(b, vec!["1", "2"]);
        let c = toggle_pick(&b, "1");
        assert_eq!(c, vec!["2"]);
        // もとの並びは変えない
        assert_eq!(b, vec!["1", "2"]);
    }

    #[test]
    fn picked_edges_keep_only_lines_between_picked_nodes() {
        let tree = vec![
            node("1", None, 1),
            node("2", Some("1"), 2),
            node("3", Some("2"), 3),
        ];
        let g = build_paper_graph(&tree, &[], &[], &HashMap::new());
        let (i1, i2, i3) = (
            g.index_of("1").unwrap(),
            g.index_of("2").unwrap(),
            g.index_of("3").unwrap(),
        );
        let e = picked_edges(&g, &[i1, i2]);
        assert_eq!(e, vec![(i1, i2, EdgeKind::Tree)]);
        assert!(picked_edges(&g, &[i1, i3]).is_empty());
        // ハブ（0 番）を選んでもハブとの線は出さない
        assert_eq!(
            picked_edges(&g, &[0, i1, i2]),
            vec![(i1, i2, EdgeKind::Tree)]
        );
    }
}
