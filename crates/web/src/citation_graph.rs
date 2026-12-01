//! 論文ライブラリの「引用グラフ」: 中心の論文の周りに、引用している論文を点で並べる（グラフビュー）。
//!
//! - 点をタップして選び、「🕸 引用を生成」でその論文を読み込み、参考文献をさらに外側へ広げる（`/api/library/citations`）
//! - 同じ arXiv の論文は 1 つの点にまとめ、ほかの論文からも引用されていれば線を足す
//! - arXiv ID の分からない参考文献は「arXiv で探す」で題名から探し、同じ題名の論文が見つかればつなぐ
//!
//! 参考文献は本文の HTML から取り出すだけで、LLM は使わない。グラフはこの画面の中だけで持ち、保存しない。

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, RichText, Sense, Stroke, Vec2};
use paper_reader_shared::citations::{
    CitationGraph, CitationsResponse, build_graph, radial_layout, same_title,
};
use paper_reader_shared::library::{LibraryPut, arxiv_base_id};
use paper_reader_shared::{ReadLaterPut, SearchSort, title_search_query};

use crate::library_view::{Action, add_menu};
use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// 点を選べる距離（画面の px）
const HIT_RADIUS: f32 = 14.0;
const MIN_ZOOM: f32 = 0.08;
const MAX_ZOOM: f32 = 4.0;
/// これより拡大したら、すべての点に題名を出す
const LABEL_ZOOM: f32 = 1.1;
/// 点の横に出す題名の長さ（文字数）
const LABEL_CHARS: usize = 26;

#[derive(Default)]
pub struct GraphState {
    /// 中心の論文（版なしの arXiv ID, 題名）
    pub center: Option<(String, String)>,
    /// 参考文献を取り出した論文
    expanded: HashMap<String, CitationsResponse>,
    loading: HashSet<String>,
    /// 論文ごと・点ごとの失敗（キーは arXiv ID か点のキー）
    errors: HashMap<String, String>,
    /// 題名で arXiv を探している点
    resolving: HashSet<String>,
    /// 選んでいる点のキー
    selected: Option<String>,
    /// 組み立てたグラフと配置（`rev` が変わったら作り直す）
    built: Option<Built>,
    rev: u64,
    pan: Vec2,
    zoom: f32,
    /// 次の描画で全体が収まるように合わせる
    fit: bool,
    /// 中心を一度決めたか（読んでいる論文を既定にするのは最初だけ）
    initialized: bool,
}

struct Built {
    rev: u64,
    graph: CitationGraph,
    pos: Vec<Pos2>,
    /// 配置の中心からいちばん遠い点までの距離
    extent: f32,
}

impl GraphState {
    fn ensure_built(&mut self) {
        let Some((id, title)) = &self.center else {
            self.built = None;
            return;
        };
        if self.built.as_ref().is_some_and(|b| b.rev == self.rev) {
            return;
        }
        let graph = build_graph(id, title, &self.expanded);
        let pos: Vec<Pos2> = radial_layout(&graph.children)
            .into_iter()
            .map(|(x, y)| Pos2::new(x, y))
            .collect();
        let extent = pos
            .iter()
            .map(|p| p.to_vec2().length())
            .fold(0.0_f32, f32::max);
        self.built = Some(Built {
            rev: self.rev,
            graph,
            pos,
            extent,
        });
    }

    fn changed(&mut self) {
        self.rev += 1;
    }
}

/// グラフの中心を決め、その論文の引用を取り出す。
pub fn set_center(this: &SharedRef, ctx: &egui::Context, id: &str, title: &str) {
    let Some(id) = arxiv_base_id(id).map(str::to_string) else {
        return;
    };
    {
        let mut s = this.borrow_mut();
        let g = &mut s.library.graph;
        g.initialized = true;
        g.center = Some((id.clone(), title.to_string()));
        g.selected = None;
        g.pan = Vec2::ZERO;
        g.fit = true;
        g.changed();
    }
    expand(this, ctx, &id);
}

/// 読んでいる論文（arXiv）があれば、最初に開いたときの中心にする。
fn init_center(this: &SharedRef, ctx: &egui::Context) {
    let (current, loading) = {
        let s = this.borrow();
        if s.library.graph.initialized {
            return;
        }
        let current = s
            .paper_ref()
            .and_then(|(id, title)| arxiv_base_id(&id).map(|b| (b.to_string(), title)))
            .or_else(|| {
                // 読んでいなければツリーのいちばん上の論文
                s.library
                    .nodes
                    .iter()
                    .min_by_key(|n| (n.parent_id.is_some(), n.added_at))
                    .map(|n| (n.paper_id.clone(), n.title.clone()))
            });
        (current, s.library.loading)
    };
    match current {
        Some((id, title)) => set_center(this, ctx, &id, &title),
        // ツリーを読み込み中なら、読み終わってから決める
        None => this.borrow_mut().library.graph.initialized = !loading,
    }
}

/// 論文を読み込み、参考文献をグラフに広げる。
fn expand(this: &SharedRef, ctx: &egui::Context, id: &str) {
    let id = id.to_string();
    {
        let mut s = this.borrow_mut();
        let g = &mut s.library.graph;
        if g.expanded.contains_key(&id) || !g.loading.insert(id.clone()) {
            return;
        }
        g.errors.remove(&id);
    }
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_citations(&id).await;
        {
            let mut s = this.borrow_mut();
            let g = &mut s.library.graph;
            g.loading.remove(&id);
            match result {
                Ok(r) if r.citations.is_empty() => {
                    g.errors.insert(
                        id.clone(),
                        "参考文献を見つけられませんでした（HTML 版に参考文献の一覧が無い論文です）"
                            .into(),
                    );
                }
                Ok(r) => {
                    g.expanded.insert(id.clone(), r);
                    g.changed();
                }
                Err(e) => {
                    g.errors.insert(id.clone(), e);
                }
            }
        }
        ctx.request_repaint();
    });
}

/// 広げた引用を畳む（取り出した結果は捨てる。もう一度開くときはサーバーのキャッシュから読む）。
fn collapse(this: &SharedRef, id: &str) {
    let mut s = this.borrow_mut();
    let g = &mut s.library.graph;
    if g.expanded.remove(id).is_some() {
        g.changed();
    }
}

/// arXiv ID の分からない参考文献を、題名で arXiv から探してつなぐ。
fn resolve(this: &SharedRef, ctx: &egui::Context, key: String, title: String) {
    // 点のキーは `<引用元の arXiv ID>#<番号>`
    let Some((parent, index)) = key
        .rsplit_once('#')
        .and_then(|(p, i)| Some((p.to_string(), i.parse::<usize>().ok()?)))
    else {
        return;
    };
    {
        let mut s = this.borrow_mut();
        let g = &mut s.library.graph;
        if !g.resolving.insert(key.clone()) {
            return;
        }
        g.errors.remove(&key);
    }
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result =
            crate::api::fetch_search(&title_search_query(&title), 0, SearchSort::Relevance).await;
        {
            let mut s = this.borrow_mut();
            let g = &mut s.library.graph;
            g.resolving.remove(&key);
            match result {
                Ok(r) => match r.items.iter().find(|it| same_title(&it.title, &title)) {
                    Some(item) => {
                        let id = arxiv_base_id(&item.id).unwrap_or(&item.id).to_string();
                        if let Some(c) = g
                            .expanded
                            .get_mut(&parent)
                            .and_then(|r| r.citations.get_mut(index))
                        {
                            c.arxiv_id = Some(id.clone());
                            c.title = Some(item.title.clone());
                            g.selected = Some(id);
                            g.changed();
                        }
                    }
                    None => {
                        g.errors
                            .insert(key, "arXiv で同じ題名の論文が見つかりませんでした".into());
                    }
                },
                Err(e) => {
                    g.errors.insert(key, e);
                }
            }
        }
        ctx.request_repaint();
    });
}

// ───────────── 画面 ─────────────

/// グラフの上の行: 中心の論文と、中心を変えるメニュー。
pub fn header(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    init_center(this, &ctx);
    let mut chosen: Option<(String, String)> = None;
    let mut fit = false;
    {
        let s = this.borrow();
        let g = &s.library.graph;
        ui.horizontal_wrapped(|ui| {
            match &g.center {
                Some((id, title)) => {
                    ui.label(RichText::new("中心:").size(12.5).color(p.weak));
                    let short: String = title.chars().take(60).collect();
                    ui.label(RichText::new(short).size(13.0).strong().color(p.strong))
                        .on_hover_text(format!("{title}\narXiv:{id}"));
                }
                None => {
                    ui.label(RichText::new("中心の論文を選んでください").color(p.weak));
                }
            }
            ui.menu_button("中心を変える ▾", |ui| {
                ui.set_max_width(360.0);
                if let Some((id, title)) = s
                    .paper_ref()
                    .and_then(|(id, t)| arxiv_base_id(&id).map(|b| (b.to_string(), t)))
                {
                    ui.label(RichText::new("読んでいる論文:").size(12.0));
                    if ui
                        .button(title.chars().take(60).collect::<String>())
                        .clicked()
                    {
                        chosen = Some((id, title));
                    }
                    ui.separator();
                }
                if s.library.nodes.is_empty() {
                    ui.label(RichText::new("ツリーに論文がありません").size(12.0));
                } else {
                    ui.label(RichText::new("ツリーの論文:").size(12.0));
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (i, depth) in paper_reader_shared::library::tree_order(&s.library.nodes)
                        {
                            let n = &s.library.nodes[i];
                            let title: String = n.title.chars().take(60).collect();
                            if ui
                                .button(format!("{}{}", "　".repeat(depth), title))
                                .clicked()
                            {
                                chosen = Some((n.paper_id.clone(), n.title.clone()));
                            }
                        }
                    });
            });
            if g.center.is_some()
                && theme::subtle_button(ui, "全体を表示")
                    .on_hover_text("グラフ全体が収まるように表示します")
                    .clicked()
            {
                fit = true;
            }
        });
        ui.label(
            RichText::new(
                "点を選び「🕸 引用を生成」で、その論文の参考文献を外側に広げます。\
                 ドラッグで移動、ピンチ・ホイールで拡大縮小。",
            )
            .size(12.0)
            .color(p.weak),
        );
    }
    if let Some((id, title)) = chosen {
        set_center(this, &ctx, &id, &title);
    }
    if fit {
        this.borrow_mut().library.graph.fit = true;
    }
}

/// 点の色と大きさ。
fn node_style(p: &Palette, is_root: bool, expanded: bool, has_id: bool) -> (f32, Color32) {
    if is_root {
        (11.0, p.accent)
    } else if expanded {
        (8.5, p.accent)
    } else if has_id {
        (6.0, p.accent.gamma_multiply(0.55))
    } else {
        (4.5, p.weak.gamma_multiply(0.7))
    }
}

/// グラフを描き、移動・拡大縮小・選択を受け付ける。
pub fn canvas(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, height: f32) {
    let size = Vec2::new(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        egui::CornerRadius::same(12),
        p.card,
        Stroke::new(1.0, p.card_stroke),
        egui::StrokeKind::Inside,
    );

    let mut s = this.borrow_mut();
    let tree_ids: HashSet<String> = s.library.nodes.iter().map(|n| n.paper_id.clone()).collect();
    let g = &mut s.library.graph;
    g.ensure_built();
    let Some(built) = &g.built else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "中心にする論文を「中心を変える」から選んでください",
            FontId::proportional(13.0),
            p.weak,
        );
        return;
    };
    if g.zoom <= 0.0 || g.fit {
        let fit = (rect.width().min(rect.height()) / 2.0 - 30.0) / built.extent.max(1.0);
        g.zoom = fit.clamp(MIN_ZOOM, 1.0);
        g.pan = Vec2::ZERO;
        g.fit = false;
    }

    // 移動と拡大縮小（指の位置を中心に）
    if response.dragged() {
        g.pan += response.drag_delta();
    }
    if let Some(pointer) = response.hover_pos() {
        let (pinch, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
        let factor = pinch * (scroll / 400.0).exp();
        if (factor - 1.0).abs() > 1e-4 {
            let new_zoom = (g.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            let origin = rect.center() + g.pan;
            let world = (pointer - origin) / g.zoom;
            g.pan = pointer - rect.center() - world * new_zoom;
            g.zoom = new_zoom;
        }
    }
    let origin = rect.center() + g.pan;
    let zoom = g.zoom;
    let to_screen = |w: Pos2| origin + w.to_vec2() * zoom;

    let graph = &built.graph;
    let screen: Vec<Pos2> = built.pos.iter().map(|&w| to_screen(w)).collect();
    let visible = rect.expand(40.0);

    // いちばん近い点（選択・ホバー）
    let nearest = |at: Pos2| -> Option<usize> {
        screen
            .iter()
            .enumerate()
            .map(|(i, s)| (i, s.distance(at)))
            .filter(|(_, d)| *d <= HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let hovered = response.hover_pos().and_then(nearest);
    if response.clicked() {
        g.selected = response
            .interact_pointer_pos()
            .and_then(nearest)
            .map(|i| graph.nodes[i].key.clone());
    }
    let selected = g
        .selected
        .as_ref()
        .and_then(|k| graph.nodes.iter().position(|n| &n.key == k));

    // 線: 選んだ点につながる線は濃く
    let tree_edge = Stroke::new(1.0, p.card_stroke);
    let cross_edge = Stroke::new(1.0, p.accent.gamma_multiply(0.35));
    let hot_edge = Stroke::new(1.8, p.accent);
    let in_tree_edge: HashSet<(usize, usize)> = graph
        .children
        .iter()
        .enumerate()
        .flat_map(|(from, kids)| kids.iter().map(move |&to| (from, to)))
        .collect();
    for &(a, b) in &graph.edges {
        let (pa, pb) = (screen[a], screen[b]);
        if !visible.contains(pa) && !visible.contains(pb) {
            continue;
        }
        let stroke = if selected.is_some_and(|s| s == a || s == b) {
            hot_edge
        } else if in_tree_edge.contains(&(a, b)) {
            tree_edge
        } else {
            cross_edge
        };
        painter.line_segment([pa, pb], stroke);
    }

    // 点と題名
    for (i, node) in graph.nodes.iter().enumerate() {
        let at = screen[i];
        if !visible.contains(at) {
            continue;
        }
        let id = node.arxiv_id.as_deref();
        let expanded = id.is_some_and(|id| g.expanded.contains_key(id));
        let loading = id.is_some_and(|id| g.loading.contains(id));
        let (r, color) = node_style(p, i == 0, expanded, id.is_some());
        painter.circle_filled(at, r, color);
        if id.is_some_and(|id| tree_ids.contains(id)) {
            painter.circle_stroke(at, r + 2.0, Stroke::new(1.5, p.ok));
        }
        if loading {
            painter.circle_stroke(at, r + 4.0, Stroke::new(1.5, p.accent.gamma_multiply(0.6)));
        }
        if selected == Some(i) {
            painter.circle_stroke(at, r + 3.5, Stroke::new(2.5, p.strong));
        }
        let show_label =
            i == 0 || expanded || selected == Some(i) || hovered == Some(i) || zoom >= LABEL_ZOOM;
        if show_label {
            let mut label: String = node.title.chars().take(LABEL_CHARS).collect();
            if node.title.chars().count() > LABEL_CHARS {
                label.push('…');
            }
            if loading {
                label.push_str("（読み込み中）");
            }
            painter.text(
                at + Vec2::new(0.0, r + 3.0),
                Align2::CENTER_TOP,
                label,
                FontId::proportional(if i == 0 { 13.0 } else { 11.0 }),
                if i == 0 || selected == Some(i) {
                    p.strong
                } else {
                    p.text
                },
            );
        }
    }
    if graph.truncated {
        painter.text(
            rect.left_bottom() + Vec2::new(10.0, -8.0),
            Align2::LEFT_BOTTOM,
            "点が多すぎるため、一部の引用を省いています（引用を畳むと出ます）",
            FontId::proportional(11.0),
            p.weak,
        );
    }
    let count = graph.nodes.len();
    painter.text(
        rect.right_top() + Vec2::new(-10.0, 8.0),
        Align2::RIGHT_TOP,
        format!("{count} 本"),
        FontId::proportional(11.0),
        p.weak,
    );
    let hover_title = hovered.map(|i| graph.nodes[i].title.clone());
    drop(s);
    if let Some(title) = hover_title {
        response.on_hover_text_at_pointer(title);
    }
}

/// 選んだ点（選んでいなければ中心）の詳しい情報と操作。
pub fn details(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    enum Op {
        Expand(String),
        Collapse(String),
        Center(String, String),
        Resolve(String, String),
    }
    let mut op = None;
    {
        let s = this.borrow();
        let g = &s.library.graph;
        let Some(built) = &g.built else {
            return;
        };
        let graph = &built.graph;
        let index = g
            .selected
            .as_ref()
            .and_then(|k| graph.nodes.iter().position(|n| &n.key == k))
            .unwrap_or(0);
        let node = &graph.nodes[index];
        let is_center = index == 0;
        let id = node.arxiv_id.clone();
        let later: HashSet<&str> = s.read_later.items.iter().map(|i| i.id.as_str()).collect();
        let in_tree = id
            .as_deref()
            .is_some_and(|id| s.library.nodes.iter().any(|n| n.paper_id == id));

        theme::card(ui, |ui| {
            let head = if is_center {
                "中心の論文".to_string()
            } else if node.label.is_empty() {
                "引用している論文".to_string()
            } else {
                format!("引用している論文 {}", node.label)
            };
            ui.label(RichText::new(head).size(12.0).color(p.weak));
            ui.label(
                RichText::new(&node.title)
                    .size(15.0)
                    .strong()
                    .color(p.strong),
            );
            if !node.text.is_empty() && node.text != node.title {
                ui.label(RichText::new(&node.text).size(12.5).color(p.text));
            }
            ui.label(
                RichText::new(match &id {
                    Some(id) => format!("arXiv:{id}"),
                    None => "arXiv ID が分かりません（参考文献に書かれていません）".to_string(),
                })
                .size(12.0)
                .color(p.weak),
            );

            // 引用の状態
            if let Some(id) = &id {
                if g.loading.contains(id) {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("論文を読み込み、参考文献を取り出しています…")
                                .size(12.5)
                                .color(p.weak),
                        );
                    });
                } else if let Some(r) = g.expanded.get(id) {
                    let with_id = r.citations.iter().filter(|c| c.arxiv_id.is_some()).count();
                    ui.label(
                        RichText::new(format!(
                            "引用 {} 本を表示中（うち arXiv の論文 {with_id} 本）",
                            r.citations.len()
                        ))
                        .size(12.5)
                        .color(p.accent),
                    );
                }
            }
            if let Some(e) = g.errors.get(id.as_deref().unwrap_or(&node.key)) {
                ui.label(RichText::new(e).size(12.5).color(p.error));
            }

            ui.horizontal_wrapped(|ui| {
                match &id {
                    Some(id) => {
                        let expanded = g.expanded.contains_key(id);
                        if !expanded
                            && !g.loading.contains(id)
                            && theme::primary_button(ui, "🕸 引用を生成", true)
                                .on_hover_text(
                                    "この論文を読み込み、参考文献をグラフの外側に広げます",
                                )
                                .clicked()
                        {
                            op = Some(Op::Expand(id.clone()));
                        }
                        if expanded
                            && !is_center
                            && theme::subtle_button(ui, "引用を畳む").clicked()
                        {
                            op = Some(Op::Collapse(id.clone()));
                        }
                        if theme::subtle_button(ui, "読む").clicked() {
                            actions.push(Action::Open(id.clone()));
                        }
                        if !is_center
                            && theme::subtle_button(ui, "中心にする")
                                .on_hover_text("この論文を真ん中にして、グラフを作り直します")
                                .clicked()
                        {
                            op = Some(Op::Center(id.clone(), node.title.clone()));
                        }
                        if in_tree {
                            theme::chip(ui, "ツリーにあり", p.ok, p.ok.gamma_multiply(0.15));
                        } else if let Some(parent) = add_menu(
                            ui,
                            "＋ ツリーに追加 ▾",
                            &s.library.nodes,
                            &HashSet::new(),
                        ) {
                            actions.push(Action::AddToTree(LibraryPut {
                                paper_id: id.clone(),
                                parent_id: parent,
                                title: node.title.clone(),
                                authors: Vec::new(),
                                summary: String::new(),
                            }));
                        }
                        if !later.contains(id.as_str())
                            && theme::subtle_button(ui, "＋ 後で読む").clicked()
                        {
                            actions.push(Action::AddLater(ReadLaterPut {
                                paper_id: id.clone(),
                                title: node.title.clone(),
                                authors: Vec::new(),
                            }));
                        }
                        ui.hyperlink_to(
                            RichText::new("arXiv ↗").size(12.5),
                            format!("https://arxiv.org/abs/{id}"),
                        );
                    }
                    None => {
                        if g.resolving.contains(&node.key) {
                            ui.spinner();
                            ui.label(RichText::new("arXiv で探しています…").size(12.5));
                        } else if theme::subtle_button(ui, "🔎 arXiv で探す")
                            .on_hover_text(
                                "題名で arXiv を検索し、同じ題名の論文が見つかればつなぎます（引用を生成できるようになります）",
                            )
                            .clicked()
                        {
                            op = Some(Op::Resolve(node.key.clone(), node.title.clone()));
                        }
                    }
                }
            });
        });
    }
    match op {
        Some(Op::Expand(id)) => expand(this, &ctx, &id),
        Some(Op::Collapse(id)) => collapse(this, &id),
        Some(Op::Center(id, title)) => set_center(this, &ctx, &id, &title),
        Some(Op::Resolve(key, title)) => resolve(this, &ctx, key, title),
        None => {}
    }
}
