use std::collections::HashSet;

use super::*;

fn node(id: &str, parent: &str) -> GraphNode {
    GraphNode {
        id: id.into(),
        parent: parent.into(),
    }
}

fn set(v: &[&str]) -> HashSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn graph(papers: Vec<GraphNode>) -> SheafGraph {
    SheafGraph {
        name: "G".into(),
        papers,
    }
}

fn pairs(p: &GraphPlan) -> Vec<(&str, &str)> {
    p.nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent.as_str()))
        .collect()
}

#[test]
fn parents_come_before_their_children() {
    let g = graph(vec![
        node("c", "b"),
        node("b", "a"),
        node("a", ""),
        node("d", "a"),
    ]);
    let p = plan(&g, &set(&["a", "b", "c", "d"]), &set(&[])).unwrap();
    let got = pairs(&p);
    assert_eq!(got.len(), 4);
    assert!(got.contains(&("c", "b")) && got.contains(&("d", "a")));
    for (i, (_, parent)) in got.iter().enumerate() {
        assert!(
            parent.is_empty() || got[..i].iter().any(|(id, _)| id == parent),
            "{got:?}"
        );
    }
    assert!(p.unknown.is_empty() && p.elsewhere.is_empty());
}

#[test]
fn papers_already_in_another_tree_stay_there() {
    // b はほかのツリーにある。その子は、いちばん近い親につなぐ
    let g = graph(vec![
        node("a", ""),
        node("b", "a"),
        node("c", "b"),
        node("x", "a"),
    ]);
    let p = plan(&g, &set(&["a", "b", "c"]), &set(&["b"])).unwrap();
    assert_eq!(pairs(&p), [("a", ""), ("c", "a")]);
    assert_eq!(
        (p.elsewhere, p.unknown),
        (vec!["b".to_string()], vec!["x".to_string()])
    );
    // 親が送られていないときは、いちばん上に置く
    let g = graph(vec![node("a", "zzz")]);
    assert_eq!(
        pairs(&plan(&g, &set(&["a"]), &set(&[])).unwrap()),
        [("a", "")]
    );
}

#[test]
fn loops_and_empty_graphs_are_refused() {
    let g = graph(vec![node("a", "b"), node("b", "a")]);
    assert!(
        plan(&g, &set(&["a", "b"]), &set(&[]))
            .unwrap_err()
            .contains("輪")
    );
    let g = graph(vec![node("a", "a")]);
    assert!(plan(&g, &set(&["a"]), &set(&[])).is_err());
    assert!(plan(&graph(vec![]), &set(&["a"]), &set(&[])).is_err());
    let all_elsewhere = graph(vec![node("a", "")]);
    assert!(
        plan(&all_elsewhere, &set(&["a"]), &set(&["a"]))
            .unwrap_err()
            .contains("ほかのツリー")
    );
    // 同じ論文が 2 回来たら、はじめのほうだけを使う
    let g = graph(vec![node("a", ""), node("b", "a"), node("b", "")]);
    assert_eq!(
        plan(&g, &set(&["a", "b"]), &set(&[])).unwrap().nodes.len(),
        2
    );
}
