//! 論文ライブラリの「引用グラフ」: 中心の論文の周りに、引用している論文を点で並べる（グラフビュー）。
//!
//! - 配置は力学モデル（つながった点は寄り、点どうしは離れる）で、動きながら落ち着く。
//!   点の大きさはつながりの数で決め、触れた点とつながる点を浮かび上がらせ、ほかを薄くする
//! - 点はつかんで動かせ、題名は拡大につれて浮かび上がる。題名は大事な順（触れている点・選んだ点・中心・
//!   広げた点・つながりの多い点）に置き、先に置いた題名と重なるものは出さない（読める分だけ出す）
//! - ホイール・ピンチで指の位置を中心に拡大縮小し、空いた所のドラッグで動かす。右下の ＋ − ⛶ でも操作できる
//! - 点をタップして選び、「🕸 引用を生成」でその論文を読み込み、参考文献をさらに外側へ広げる（`/api/library/citations`）
//! - 同じ arXiv の論文は 1 つの点にまとめ、ほかの論文からも引用されていれば線を足す
//! - arXiv ID の分からない参考文献は「arXiv で探す」で題名から探し、同じ題名の論文が見つかればつなぐ
//!
//! 参考文献は本文の HTML から取り出すだけで、LLM は使わない。グラフはこの画面の中だけで持ち、保存しない。

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, RichText, Sense, Stroke, Vec2};
use paper_reader_shared::citations::{
    CitationGraph, CitationsResponse, ForceLayout, build_graph, radial_layout, same_title,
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
/// 拡大するにつれて、この範囲ですべての点の題名を浮かび上がらせる
const LABEL_FADE_FROM: f32 = 0.7;
const LABEL_ZOOM: f32 = 1.1;
/// 1 フレームで進める配置の計算の回数（点が多いときは 1 回）
const TICKS_PER_FRAME: usize = 3;
const TICKS_MANY_NODES: usize = 400;
/// 点の横に出す題名の長さ（文字数）
const LABEL_CHARS: usize = 26;
/// 右下の操作ボタン（＋ − ⤢）の 1 つの大きさと、ボタン 1 回の拡大率
const CONTROL_SIZE: f32 = 28.0;
const CONTROL_ZOOM_STEP: f32 = 1.3;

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
    /// 全体が収まるように表示を合わせ続ける（配置が動いているあいだも追う。利用者が動かしたらやめる）
    fit: bool,
    /// 指で動かしている点
    dragging: Option<usize>,
    /// 中心を一度決めたか（読んでいる論文を既定にするのは最初だけ）
    initialized: bool,
}

struct Built {
    rev: u64,
    graph: CitationGraph,
    /// 力学モデルの配置（描くたびに少しずつ落ち着かせる）
    layout: ForceLayout,
    /// 点ごとのつながっている点（ホバー・選択で周りを浮かび上がらせる）
    neighbors: Vec<Vec<usize>>,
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
        let pos = seed_positions(&graph, self.built.as_ref());
        let layout = ForceLayout::new(pos, &graph.edges);
        let mut neighbors = vec![Vec::new(); graph.nodes.len()];
        for &(a, b) in &graph.edges {
            if a < neighbors.len() && b < neighbors.len() {
                neighbors[a].push(b);
                neighbors[b].push(a);
            }
        }
        self.dragging = None;
        self.built = Some(Built {
            rev: self.rev,
            graph,
            layout,
            neighbors,
        });
    }

    /// 見ている範囲（全体を合わせる・指で動かす）を初めに戻す。
    fn reset_view(&mut self) {
        self.pan = Vec2::ZERO;
        self.fit = true;
        self.dragging = None;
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
        // 前の中心のグラフの配置は引き継がない
        g.built = None;
        g.zoom = 0.0;
        g.reset_view();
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
        let result = crate::api::fetch_search(
            &title_search_query(&title),
            0,
            SearchSort::Relevance,
            paper_reader_shared::SearchSource::Arxiv,
        )
        .await;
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

/// 配置の初めの位置。前のグラフにあった点はその位置のまま、新しい点はその親の近くから動き出す。
fn seed_positions(graph: &CitationGraph, old: Option<&Built>) -> Vec<(f32, f32)> {
    let Some(old) = old else {
        return radial_layout(&graph.children);
    };
    let kept: HashMap<&str, (f32, f32)> = old
        .graph
        .nodes
        .iter()
        .zip(&old.layout.pos)
        .map(|(n, &p)| (n.key.as_str(), p))
        .collect();
    let keys: Vec<&str> = graph.nodes.iter().map(|n| n.key.as_str()).collect();
    paper_reader_shared::citations::seed_layout(&graph.children, &keys, &kept)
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
                    ui.label(RichText::new("論文ツリーに論文がありません").size(12.0));
                } else {
                    ui.label(RichText::new("論文ツリーの論文:").size(12.0));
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
                 点に触れるとつながる論文が浮かび上がります。点はつかんで動かせ、\
                 何もないところのドラッグで移動、ピンチ・ホイールで拡大縮小。",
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

/// 点の大きさと色。線の多い点ほど大きくする（Obsidian のグラフビューのように）。
fn node_style(
    p: &Palette,
    is_root: bool,
    expanded: bool,
    has_id: bool,
    degree: usize,
) -> (f32, Color32) {
    let r = (3.5 + 1.3 * (degree as f32).sqrt()).min(13.0);
    if is_root {
        (r.max(10.0) + 2.0, p.accent)
    } else if expanded {
        (r.max(7.0), p.accent)
    } else if has_id {
        (r, p.text.gamma_multiply(0.75))
    } else {
        (r.min(5.0), p.weak.gamma_multiply(0.6))
    }
}

/// 色を薄くする（周りを浮かび上がらせるとき、関係のない点と線に使う）。
fn faded(c: Color32, t: f32) -> Color32 {
    c.gamma_multiply(1.0 - 0.82 * t)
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
    let Some(built) = g.built.as_mut() else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "中心にする論文を「中心を変える」から選んでください",
            FontId::proportional(13.0),
            p.weak,
        );
        return;
    };
    // 配置を少し進める（落ち着くまで描き直す）
    let ticks = if built.graph.nodes.len() > TICKS_MANY_NODES {
        1
    } else {
        TICKS_PER_FRAME
    };
    for _ in 0..ticks {
        built.layout.step();
    }
    let moving = !built.layout.settled();

    // 全体が収まるように合わせる（配置が動いているあいだは滑らかに追う）
    let fit_zoom = ((rect.width().min(rect.height()) / 2.0 - 36.0)
        / built.layout.extent().max(1.0))
    .clamp(MIN_ZOOM, 1.4);
    if g.zoom <= 0.0 {
        g.zoom = fit_zoom;
    }
    let mut easing = false;
    if g.fit {
        let dz = fit_zoom - g.zoom;
        let dp = -g.pan;
        if dz.abs() > 1e-3 || dp.length() > 0.5 {
            g.zoom += dz * 0.25;
            g.pan += dp * 0.25;
            easing = true;
        } else {
            g.zoom = fit_zoom;
            g.pan = Vec2::ZERO;
        }
    }

    // 画面とグラフの座標（当たり判定は、前のフレームで見えていた位置で）
    let to_screen = |pan: Vec2, zoom: f32, pos: &[(f32, f32)]| -> Vec<Pos2> {
        let origin = rect.center() + pan;
        pos.iter()
            .map(|&(x, y)| origin + Vec2::new(x, y) * zoom)
            .collect()
    };
    let origin = rect.center() + g.pan;
    let zoom = g.zoom;
    let hit = to_screen(g.pan, zoom, &built.layout.pos);
    let nearest = |at: Pos2| -> Option<usize> {
        hit.iter()
            .enumerate()
            .map(|(i, s)| (i, s.distance(at)))
            .filter(|(_, d)| *d <= HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };

    // 点をつかんで動かす。点の無いところをドラッグしたら全体を動かす
    if response.drag_started() {
        g.dragging = response
            .interact_pointer_pos()
            .and_then(nearest)
            .filter(|&i| i > 0);
        if let Some(i) = g.dragging {
            built.layout.set_pinned(i, true);
            g.selected = Some(built.graph.nodes[i].key.clone());
            // 動かしている点に合わせて表示が縮まないように
            g.fit = false;
        }
    }
    if response.dragged() {
        match (g.dragging, response.interact_pointer_pos()) {
            (Some(i), Some(at)) => {
                let w = (at - origin) / zoom;
                built.layout.set_pos(i, (w.x, w.y));
                built.layout.reheat(0.3);
            }
            _ => {
                g.pan += response.drag_delta();
                g.fit = false;
            }
        }
    }
    if response.drag_stopped()
        && let Some(i) = g.dragging.take()
    {
        built.layout.set_pinned(i, false);
        built.layout.reheat(0.1);
    }
    // 拡大縮小（指の位置を中心に）
    if let Some(pointer) = response.hover_pos() {
        let (pinch, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
        let factor = pinch * (scroll / 400.0).exp();
        if (factor - 1.0).abs() > 1e-4 {
            let new_zoom = (g.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            let world = (pointer - rect.center() - g.pan) / g.zoom;
            g.pan = pointer - rect.center() - world * new_zoom;
            g.zoom = new_zoom;
            g.fit = false;
        }
    }
    // 描くのは、このフレームの操作を反映した位置で
    let zoom = g.zoom;
    let screen = to_screen(g.pan, zoom, &built.layout.pos);

    let graph = &built.graph;
    let visible = rect.expand(40.0);
    let hovered = if g.dragging.is_some() {
        g.dragging
    } else {
        response.hover_pos().and_then(nearest)
    };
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

    // ホバー（無ければ選んだ点）とつながる点を浮かび上がらせる。
    // ほかを薄くするのは触れている（ホバー・ドラッグ）あいだだけ
    let focus = hovered.or(selected);
    let mut lit = vec![false; graph.nodes.len()];
    if let Some(f) = focus {
        lit[f] = true;
        for &n in &built.neighbors[f] {
            lit[n] = true;
        }
    }
    let dim = ui.ctx().animate_value_with_time(
        response.id.with("dim"),
        if hovered.is_some() { 1.0 } else { 0.0 },
        0.18,
    );
    let label_fade = ((zoom - LABEL_FADE_FROM) / (LABEL_ZOOM - LABEL_FADE_FROM)).clamp(0.0, 1.0);

    // 線: 細く控えめに。浮かび上がらせた点の線はアクセント色で
    let edge = p.weak.gamma_multiply(0.45);
    let mut hot = Vec::new();
    for &(a, b) in &graph.edges {
        let (pa, pb) = (screen[a], screen[b]);
        if !visible.contains(pa) && !visible.contains(pb) {
            continue;
        }
        if focus.is_some_and(|f| f == a || f == b) {
            hot.push((pa, pb));
        } else {
            painter.line_segment([pa, pb], Stroke::new(0.9, faded(edge, dim)));
        }
    }
    for (pa, pb) in hot {
        painter.line_segment([pa, pb], Stroke::new(1.6, p.accent.gamma_multiply(0.9)));
    }

    // 点と題名（浮かび上がらせる点は最後に描いて上に出す。題名は点をすべて描いてから、重ならないように置く）
    let mut labels: Vec<LabelCandidate> = Vec::new();
    let mut order: Vec<usize> = (0..graph.nodes.len()).collect();
    order.sort_by_key(|&i| (lit[i], Some(i) == focus));
    for i in order {
        let node = &graph.nodes[i];
        let at = screen[i];
        if !visible.contains(at) {
            continue;
        }
        let id = node.arxiv_id.as_deref();
        let expanded = id.is_some_and(|id| g.expanded.contains_key(id));
        let loading = id.is_some_and(|id| g.loading.contains(id));
        let (r, mut color) = node_style(p, i == 0, expanded, id.is_some(), built.layout.degree(i));
        let fade = if lit[i] { 0.0 } else { dim };
        if lit[i] && focus.is_some() {
            if Some(i) == focus {
                color = p.accent;
                // 光の輪
                painter.circle_filled(at, r + 6.0, p.accent.gamma_multiply(0.18));
            } else if !expanded && i != 0 {
                color = p.accent.gamma_multiply(0.8);
            }
        }
        if i == 0 {
            // 中心の論文: 外側に淡い輪を重ねて、どこから広がっているかを分かりやすくする
            painter.circle_filled(at, r + 9.0, faded(p.accent.gamma_multiply(0.10), fade));
            painter.circle_stroke(
                at,
                r + 4.0,
                Stroke::new(1.2, faded(p.accent.gamma_multiply(0.55), fade)),
            );
        }
        painter.circle_filled(at, r, faded(color, fade));
        if id.is_some_and(|id| tree_ids.contains(id)) {
            painter.circle_stroke(at, r + 2.0, Stroke::new(1.5, faded(p.ok, fade)));
        }
        if loading {
            let t = ui.input(|inp| inp.time) as f32;
            let pulse = 3.0 + 2.0 * (t * 4.0).sin().abs();
            painter.circle_stroke(
                at,
                r + pulse,
                Stroke::new(1.5, p.accent.gamma_multiply(0.6)),
            );
        }
        if selected == Some(i) {
            painter.circle_stroke(at, r + 3.5, Stroke::new(2.0, p.strong));
        }
        // 題名: 中心・広げた点・浮かび上がらせた点はいつも、ほかは拡大につれて浮かび上がる
        let always = i == 0 || expanded || lit[i] || selected == Some(i);
        let alpha = if always {
            1.0 - fade
        } else {
            label_fade * (1.0 - dim)
        };
        if alpha > 0.02 {
            let mut label: String = node.title.chars().take(LABEL_CHARS).collect();
            if node.title.chars().count() > LABEL_CHARS {
                label.push('…');
            }
            if loading {
                label.push_str("（読み込み中）");
            }
            let strong = i == 0 || Some(i) == focus || selected == Some(i);
            // 大事な順: 触れている点 > 選んだ点 > 中心 > 広げた点 > つながる点 > つながりの多い点
            let priority = (
                Some(i) == focus,
                selected == Some(i),
                i == 0,
                expanded,
                lit[i],
                built.layout.degree(i),
            );
            labels.push(LabelCandidate {
                priority,
                at: at + Vec2::new(0.0, r + 4.0),
                text: label,
                size: if i == 0 { 13.0 } else { 11.0 },
                color: (if strong { p.strong } else { p.text }).gamma_multiply(alpha),
                backdrop: alpha,
            });
        }
    }
    draw_labels(&painter, p, labels);
    if moving || easing || !g.loading.is_empty() {
        ui.ctx().request_repaint();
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
    if zoom_controls(ui, rect, p, g) {
        g.reset_view();
    }
    drop(s);
    if let Some(title) = hover_title {
        response.on_hover_text_at_pointer(title);
    }
}

/// 置こうとしている題名。
struct LabelCandidate {
    priority: (bool, bool, bool, bool, bool, usize),
    /// 題名の上の真ん中（点の下）
    at: Pos2,
    text: String,
    size: f32,
    color: Color32,
    /// 下地の濃さ（題名と一緒に薄くする）
    backdrop: f32,
}

/// 題名を大事な順に置き、先に置いたものと重なるものは出さない。読みやすいよう、カードの色の下地を敷く。
fn draw_labels(painter: &egui::Painter, p: &Palette, mut labels: Vec<LabelCandidate>) {
    let clip = painter.clip_rect();
    // 見えない題名は並べる前に除く（重なりを調べる数を抑える）
    labels.retain(|l| clip.contains(l.at));
    labels.sort_by_key(|a| std::cmp::Reverse(a.priority));
    let mut placed: Vec<egui::Rect> = Vec::with_capacity(labels.len());
    for l in labels {
        let galley = painter.layout_no_wrap(l.text, FontId::proportional(l.size), l.color);
        let rect = Align2::CENTER_TOP.anchor_size(l.at, galley.size());
        let padded = rect.expand2(Vec2::new(3.0, 1.0));
        if placed.iter().any(|r| r.intersects(padded)) {
            continue;
        }
        painter.rect_filled(
            padded,
            egui::CornerRadius::same(4),
            p.card.gamma_multiply(0.82 * l.backdrop),
        );
        painter.galley(rect.min, galley, l.color);
        placed.push(padded);
    }
}

/// 右下の操作ボタン（＋ 拡大・− 縮小・⛶ 全体を表示）。⛶ を押したら true。
fn zoom_controls(ui: &mut egui::Ui, rect: egui::Rect, p: &Palette, g: &mut GraphState) -> bool {
    let mut fit = false;
    let size = Vec2::splat(CONTROL_SIZE);
    let buttons: [(&str, &str); 3] = [
        ("＋", "拡大（ホイール・ピンチでも）"),
        ("−", "縮小"),
        ("⛶", "全体を表示"),
    ];
    for (k, (label, tip)) in buttons.into_iter().enumerate() {
        let min = rect.right_bottom()
            - Vec2::new(
                10.0 + CONTROL_SIZE,
                10.0 + CONTROL_SIZE * (3 - k) as f32 + 4.0 * (2 - k) as f32,
            );
        let r = egui::Rect::from_min_size(min, size);
        let resp = ui
            .put(
                r,
                egui::Button::new(RichText::new(label).size(14.0).color(p.text))
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, p.card_stroke))
                    .corner_radius(egui::CornerRadius::same(7)),
            )
            .on_hover_text(tip);
        if resp.clicked() {
            match k {
                0 => zoom_about_center(g, CONTROL_ZOOM_STEP),
                1 => zoom_about_center(g, 1.0 / CONTROL_ZOOM_STEP),
                _ => fit = true,
            }
        }
    }
    fit
}

/// 表示の真ん中を中心に拡大縮小する。
fn zoom_about_center(g: &mut GraphState, factor: f32) {
    let new_zoom = (g.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
    g.pan *= new_zoom / g.zoom.max(1e-6);
    g.zoom = new_zoom;
    g.fit = false;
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
                            theme::chip(ui, "論文ツリーにあり", p.ok, p.ok.gamma_multiply(0.15));
                        } else if let Some(parent) = add_menu(
                            ui,
                            "＋ 論文ツリーに追加 ▾",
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
