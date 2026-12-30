//! 論文グラフの下書き: AI が送った論文の親子を、新しいツリーに入れられる形に整える。
//!
//! - 1 本の論文は 1 つのツリーにだけ入る。ほかのツリーにある論文は動かさず、その子は、いちばん近い親につなぎ直す
//! - 今あるツリーは書き換えない（反映すると、新しいツリーができる）

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// 論文グラフの下書き（論文は ID で指す）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafGraph {
    /// ツリーの名前
    pub name: String,
    pub papers: Vec<GraphNode>,
}

/// 論文 1 つと、その親（空ならいちばん上）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphNode {
    pub id: String,
    pub parent: String,
}

/// 新しいツリーに入れるもの。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphPlan {
    /// 親が先に来る順
    pub nodes: Vec<GraphNode>,
    /// Sheaf にも下書きにも無い論文
    pub unknown: Vec<String>,
    /// ほかのツリーにあるので、入れない論文
    pub elsewhere: Vec<String>,
}

/// `known` は使ってよい論文、`taken` はほかのツリーにある論文。
pub fn plan(
    graph: &SheafGraph,
    known: &HashSet<String>,
    taken: &HashSet<String>,
) -> Result<GraphPlan, String> {
    let mut parent_of: HashMap<&str, &str> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for n in &graph.papers {
        if !parent_of.contains_key(n.id.as_str()) {
            parent_of.insert(&n.id, &n.parent);
            order.push(&n.id);
        }
    }
    let mut out = GraphPlan::default();
    let mut included: HashSet<&str> = HashSet::new();
    for id in &order {
        if !known.contains(*id) {
            out.unknown.push(id.to_string());
        } else if taken.contains(*id) {
            out.elsewhere.push(id.to_string());
        } else {
            included.insert(id);
        }
    }
    // いちばん近い、入れる親。親をたどって自分に戻るなら、輪になっている
    let nearest = |id: &str| -> Result<String, String> {
        let mut at = parent_of.get(id).copied().unwrap_or("");
        let mut seen = HashSet::from([id]);
        while !at.is_empty() {
            if !seen.insert(at) {
                return Err(format!("{id}: 親をたどると輪になっています"));
            }
            if included.contains(at) {
                // 輪は、入れる親の先まで確かめる
                let mut up = parent_of.get(at).copied().unwrap_or("");
                while !up.is_empty() {
                    if !seen.insert(up) {
                        return Err(format!("{id}: 親をたどると輪になっています"));
                    }
                    up = parent_of.get(up).copied().unwrap_or("");
                }
                return Ok(at.to_string());
            }
            at = parent_of.get(at).copied().unwrap_or("");
        }
        Ok(String::new())
    };
    let mut parents: Vec<(&str, String)> = Vec::new();
    for id in order.iter().filter(|id| included.contains(**id)) {
        parents.push((id, nearest(id)?));
    }
    if parents.is_empty() {
        return Err(if out.elsewhere.is_empty() {
            "この Sheaf か下書きにある論文を papers に入れてください".into()
        } else {
            "どの論文も、もうほかのツリーにあります（1 本の論文は 1 つのツリーにだけ入ります）"
                .into()
        });
    }
    let mut done: HashSet<&str> = HashSet::new();
    while out.nodes.len() < parents.len() {
        for (id, parent) in &parents {
            if !done.contains(id) && (parent.is_empty() || done.contains(parent.as_str())) {
                done.insert(id);
                out.nodes.push(GraphNode {
                    id: id.to_string(),
                    parent: parent.clone(),
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "sheaf_graph_tests.rs"]
mod tests;
