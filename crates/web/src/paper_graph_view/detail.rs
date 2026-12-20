//! 論文グラフ（#81）の下のカード（選んだ点の論文の操作）と、グラフの PNG の保存（#78・#90）。

use std::collections::HashSet;

use eframe::egui::{self, RichText};
use paper_reader_shared::ReadLaterPut;
use paper_reader_shared::library::LibraryPut;
use paper_reader_shared::paper_graph::{EdgeKind, NodeKind, PNode, PaperGraph, picked_edges};

use super::{GraphState, LABEL_CHARS, collapse, expand, focus_set, remove_seed, resolve};
use crate::library_view::{Action, add_menu};
use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// 選んだ点の論文のカードと操作。保存した論文・自動サーチ論文は論文ライブラリの同じカードを使う。
pub fn details(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    let mut op = None;
    {
        let s = this.borrow();
        let g = &s.library.graph;
        let Some(built) = &g.built else {
            return;
        };
        let graph = &built.graph;
        let Some(index) = g
            .selected
            .as_ref()
            .and_then(|k| graph.index_of(k))
            .filter(|&i| i > 0)
        else {
            summary_card(ui, p, graph);
            return;
        };
        let node = &graph.nodes[index];
        match &node.kind {
            NodeKind::Tree => crate::library_view::tree_node_card(&s, ui, p, &node.key, actions),
            NodeKind::Suggestion { parent } => {
                crate::library_view::suggestion_card(
                    &s,
                    ui,
                    p,
                    parent.as_str(),
                    &node.key,
                    actions,
                );
            }
            NodeKind::Seed | NodeKind::Cited | NodeKind::Hub => {
                other_card(&s, ui, p, node, actions, &mut op);
            }
        }
        ui.add_space(6.0);
        citation_card(ui, p, g, node, &mut op);
    }
    match op {
        Some(Op::Expand(id)) => expand(this, &ctx, &id),
        Some(Op::Collapse(id)) => collapse(this, &id),
        Some(Op::Resolve(key, title)) => resolve(this, &ctx, key, title),
        Some(Op::RemoveSeed(id)) => remove_seed(this, &id),
        None => {}
    }
}

/// 詳しい情報のカードから頼む操作。
enum Op {
    Expand(String),
    Collapse(String),
    Resolve(String, String),
    RemoveSeed(String),
}

/// 何も選んでいないとき: 点の数と、選び方の案内。
fn summary_card(ui: &mut egui::Ui, p: &Palette, graph: &PaperGraph) {
    let count = |f: fn(&NodeKind) -> bool| graph.nodes.iter().filter(|n| f(&n.kind)).count();
    let tree = count(|k| *k == NodeKind::Tree);
    let sugg = count(|k| matches!(k, NodeKind::Suggestion { .. }));
    let cited = count(|k| *k == NodeKind::Cited);
    let seeds = count(|k| *k == NodeKind::Seed);
    theme::card(ui, |ui| {
        ui.label(
            RichText::new(format!(
                "保存した論文 {tree} 本・自動サーチ論文 {sugg} 本・引用から {cited} 本・出しただけの論文 {seeds} 本"
            ))
            .size(crate::theme::caption())
            .color(p.text),
        );
        ui.label(
            RichText::new(
                "点を選ぶと、ここにその論文の操作（読む・◎ 選ぶ・自動サーチ・親を変える・外す・調査・引用を広げる）が出ます。",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
    });
}

/// 加えた論文・参考文献にだけ出る論文のカード。
fn other_card(
    s: &crate::state::Shared,
    ui: &mut egui::Ui,
    p: &Palette,
    node: &PNode,
    actions: &mut Vec<Action>,
    op: &mut Option<Op>,
) {
    let later: HashSet<&str> = s.read_later.items.iter().map(|i| i.id.as_str()).collect();
    let seed = node.kind == NodeKind::Seed;
    theme::card(ui, |ui| {
        let head = match (seed, node.label.is_empty()) {
            (true, _) => "出した論文（保存していません）".to_string(),
            (false, true) => "引用されている論文".to_string(),
            (false, false) => format!("引用されている論文 {}", node.label),
        };
        ui.label(
            RichText::new(head)
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.label(
            RichText::new(&node.title)
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        if !node.text.is_empty() && node.text != node.title {
            ui.label(
                RichText::new(&node.text)
                    .size(crate::theme::caption())
                    .color(p.text),
            );
        }
        ui.label(
            RichText::new(match &node.arxiv_id {
                Some(id) => format!("arXiv:{id}"),
                None => "arXiv ID が分かりません（参考文献に書かれていません）".to_string(),
            })
            .size(crate::theme::caption())
            .color(p.weak),
        );
        let Some(id) = &node.arxiv_id else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "読む", true).clicked() {
                actions.push(Action::Open(id.clone()));
            }
            if let Some(parent) = add_menu(
                ui,
                "＋ 論文グラフに追加 ▾",
                &s.library.nodes,
                &HashSet::new(),
            ) {
                actions.push(Action::AddToTree(LibraryPut {
                    paper_id: id.clone(),
                    parent_id: parent,
                    title: node.title.clone(),
                    authors: Vec::new(),
                    summary: String::new(),
                    tree_id: 0,
                }));
            }
            if !later.contains(id.as_str()) && theme::subtle_button(ui, "＋ 後で読む").clicked()
            {
                actions.push(Action::AddLater(ReadLaterPut {
                    paper_id: id.clone(),
                    title: node.title.clone(),
                    authors: Vec::new(),
                }));
            }
            ui.hyperlink_to(
                RichText::new("arXiv ↗").size(crate::theme::caption()),
                format!("https://arxiv.org/abs/{id}"),
            );
            if seed
                && theme::subtle_button(ui, "グラフから外す")
                    .on_hover_text("出しただけの論文をグラフから外します")
                    .clicked()
            {
                *op = Some(Op::RemoveSeed(id.clone()));
            }
        });
    });
}

/// 引用の状態と「🕸 引用を広げる」「引用を畳む」「🔎 arXiv で探す」。
fn citation_card(
    ui: &mut egui::Ui,
    p: &Palette,
    g: &GraphState,
    node: &PNode,
    op: &mut Option<Op>,
) {
    let Some(id) = &node.arxiv_id else {
        if node.kind != NodeKind::Cited {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if g.resolving.contains(&node.key) {
                ui.spinner();
                ui.label(RichText::new("arXiv で探しています…").size(crate::theme::caption()));
            } else if theme::subtle_button(ui, "\u{E30C} arXiv で探す")
                .on_hover_text(
                    "題名で arXiv を検索し、同じ題名の論文が見つかればつなぎます（引用を広げられるようになります）",
                )
                .clicked()
            {
                *op = Some(Op::Resolve(node.key.clone(), node.title.clone()));
            }
        });
        if let Some(e) = g.errors.get(&node.key) {
            ui.label(
                RichText::new(e)
                    .size(crate::theme::caption())
                    .color(p.error),
            );
        }
        return;
    };
    ui.horizontal_wrapped(|ui| {
        if g.loading.contains(id) {
            ui.spinner();
            ui.label(
                RichText::new("論文を読み込み、参考文献を取り出しています…")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        } else if let Some(r) = g.expanded.get(id) {
            let with_id = r.citations.iter().filter(|c| c.arxiv_id.is_some()).count();
            ui.label(
                RichText::new(format!(
                    "引用 {} 本を表示中（うち arXiv の論文 {with_id} 本）",
                    r.citations.len()
                ))
                .size(crate::theme::caption())
                .color(p.accent),
            );
            if theme::subtle_button(ui, "引用を畳む").clicked() {
                *op = Some(Op::Collapse(id.clone()));
            }
        } else if theme::primary_button(ui, "\u{EB58} 引用を広げる", true)
            .on_hover_text("この論文を読み込み、参考文献をグラフの外側に広げます")
            .clicked()
        {
            *op = Some(Op::Expand(id.clone()));
        }
    });
    if let Some(e) = g.errors.get(id) {
        ui.label(
            RichText::new(e)
                .size(crate::theme::caption())
                .color(p.error),
        );
    }
}

/// 今のグラフを PNG で保存する（#78。「◎ 選ぶ」・点の選択（#90）があれば、その外を薄く）。結果の文を返す。
/// `only_picked` なら選んだ点とそのあいだの線だけを描く（#90）。
pub fn save_png(this: &SharedRef, only_picked: bool) -> (bool, String) {
    use crate::tree_png::{PicEdge, PicNode};
    let s = this.borrow();
    let l = &s.library;
    let Some(built) = &l.graph.built else {
        return (false, "グラフがまだありません".into());
    };
    if built.graph.nodes.len() <= 1 {
        return (false, "グラフに論文がありません".into());
    }
    let focus = focus_set(&l.nodes, l.focus.as_deref(), built);
    let picked: Vec<usize> = l
        .graph
        .picks
        .iter()
        .filter_map(|k| built.graph.index_of(k))
        .collect();
    if only_picked && picked.is_empty() {
        return (false, "論文を選んでいません".into());
    }
    let dimmed = |i: usize| {
        focus.as_ref().is_some_and(|f| !f.contains(&i))
            || (!only_picked && !picked.is_empty() && !picked.contains(&i))
    };
    let hidden = |i: usize| only_picked && !picked.contains(&i);
    let nodes: Vec<PicNode> = built
        .graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let (x, y) = built.layout.pos[i];
            let degree = built.layout.degree(i) as f64;
            let r: f64 = (3.5 + 1.3 * degree.sqrt()).min(13.0);
            let (r, fill, ring, hollow) = match n.kind {
                NodeKind::Hub => (0.0, "#ffffff", None, false),
                NodeKind::Tree => (r.max(8.0), "#4f5bd5", Some("#2f8f5b"), false),
                NodeKind::Seed => (r.max(8.0), "#6b74dc", Some("#555555"), false),
                NodeKind::Suggestion { .. } => (r.max(6.0), "#8790e2", None, true),
                NodeKind::Cited if n.arxiv_id.is_some() => (r, "#7a7f88", None, false),
                NodeKind::Cited => (r.min(5.0), "#b8bcc4", None, false),
            };
            PicNode {
                x: f64::from(x),
                y: f64::from(y),
                r,
                fill,
                ring,
                hollow,
                label: paper_reader_shared::tree_image::clip_title(&n.title, LABEL_CHARS),
                strong: matches!(n.kind, NodeKind::Tree | NodeKind::Seed),
                dimmed: dimmed(i),
                hidden: n.kind == NodeKind::Hub || hidden(i),
            }
        })
        .collect();
    let edges: Vec<(usize, usize, EdgeKind)> = if only_picked {
        picked_edges(&built.graph, &picked)
    } else {
        built.graph.edges.clone()
    };
    let edges: Vec<PicEdge> = edges
        .into_iter()
        .filter(|e| e.2 != EdgeKind::Hub)
        .map(|(a, b, kind)| {
            let (color, width, dashed) = match kind {
                EdgeKind::Tree => ("#2f8f5b", 2.2, false),
                EdgeKind::Suggest => ("#8790e2", 1.2, true),
                _ => ("#c3c6cc", 0.9, false),
            };
            PicEdge {
                a,
                b,
                color,
                width,
                dashed,
                dimmed: dimmed(a) || dimmed(b),
            }
        })
        .collect();
    let kind = if only_picked {
        "paper-graph-selected"
    } else {
        "paper-graph"
    };
    let name = paper_reader_shared::tree_image::file_name(kind, &crate::tree_png::today());
    match crate::tree_png::save_graph("\u{EB58} 論文グラフ", &nodes, &edges, &name) {
        Ok(()) => (true, format!("画像を保存しました（{name}）")),
        Err(e) => (false, e),
    }
}
