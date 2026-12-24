//! 論文グラフ（#81）の図: 1 フレームの流れ（配置を進める → 入力 → 見た目の計算 → 描画）。
//! 入力は `input`、描画は `scene`、強調の計算は shared の `paper_graph::Emphasis`。

use std::collections::HashSet;

use eframe::egui::{self, Align2, FontId, Pos2, Sense, Stroke, Vec2};
use paper_reader_shared::citations::ForceLayout;
use paper_reader_shared::paper_graph::{Emphasis, PaperGraph, label_fade, lit_nodes};

use super::draw::{fit_view, zoom_controls};
use super::input::{self, HitMap};
use super::scene::Scene;
use super::{Built, GraphState, focus_set};
use crate::state::SharedRef;
use crate::theme::Palette;

/// 1 フレームで進める配置の計算の回数（点が多いときは 1 回）
const TICKS_PER_FRAME: usize = 3;
const TICKS_MANY_NODES: usize = 400;

/// 図を描く場所と、そこへの操作。
struct Area<'a> {
    rect: egui::Rect,
    response: &'a egui::Response,
    painter: &'a egui::Painter,
    p: &'a Palette,
    /// ホイールで拡大縮小するか（しなければページのスクロールに使う）
    wheel_zoom: bool,
}

/// グラフを描き、移動・拡大縮小・選択を受け付ける。`wheel_zoom` が false なら、ホイールはページのスクロールに使う。
pub fn canvas(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, height: f32, wheel_zoom: bool) {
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
    let area = Area {
        rect,
        response: &response,
        painter: &painter,
        p,
        wheel_zoom,
    };

    let mut s = this.borrow_mut();
    let lib = &mut s.library;
    let g = &mut lib.graph;
    g.ensure_built(&lib.nodes, &lib.suggestions);
    // 描くあいだだけ取り出し、見ている範囲・選択（`g`）と別々に書き換えられるようにする
    let Some(mut built) = g.built.take() else {
        return;
    };
    let hover_title = if built.graph.nodes.len() <= 1 {
        empty_message(&area);
        None
    } else {
        let branch = focus_set(&lib.nodes, lib.focus.as_deref(), &built);
        frame(ui, &area, g, &mut built, branch)
    };
    g.built = Some(built);
    drop(s);
    if let Some(title) = hover_title {
        response.on_hover_text_at_pointer(title);
    }
}

/// 1 フレーム分を進めて描く。触れている点があればその題名を返す。
fn frame(
    ui: &mut egui::Ui,
    area: &Area,
    g: &mut GraphState,
    built: &mut Built,
    branch: Option<HashSet<usize>>,
) -> Option<String> {
    let (rect, response) = (area.rect, area.response);
    let moving = advance(&mut built.layout, built.graph.nodes.len());
    let easing = follow_fit(g, fit_view(rect, &built.layout.pos));

    // 当たり判定は、前のフレームで見えていた位置で
    let hits = HitMap::new(rect, g, &built.layout.pos);
    input::drag(response, &hits, g, built);
    if let Some(pointer) = response.hover_pos() {
        input::zoom(ui, pointer - rect.center(), g, area.wheel_zoom);
    }
    // 描くのは、このフレームの操作を反映した位置で
    let screen = to_screen(rect, g, &built.layout.pos);
    let hovered = if g.dragging.is_some() {
        g.dragging
    } else {
        response.hover_pos().and_then(|at| hits.nearest(at))
    };
    if response.clicked() {
        input::click(ui, response, &hits, g, &built.graph);
    }

    let scene = Scene {
        painter: area.painter,
        p: area.p,
        g,
        graph: &built.graph,
        layout: &built.layout,
        screen: &screen,
        visible: rect.expand(40.0),
        emphasis: emphasis(area, g, built, hovered, branch),
        label_fade: label_fade(g.zoom),
    };
    scene.edges();
    scene.nodes();
    if moving || easing || !g.loading.is_empty() {
        ui.ctx().request_repaint();
    }
    notes(area, &built.graph);
    let hover_title = hovered.map(|i| built.graph.nodes[i].title.clone());
    if zoom_controls(ui, rect, area.p, g) {
        g.reset_view();
    }
    hover_title
}

/// 配置を少し進める。まだ動いていれば true（落ち着くまで描き直す）。
fn advance(layout: &mut ForceLayout, nodes: usize) -> bool {
    let ticks = if nodes > TICKS_MANY_NODES {
        1
    } else {
        TICKS_PER_FRAME
    };
    for _ in 0..ticks {
        layout.step();
    }
    !layout.settled()
}

/// 全体（見えないハブを除いた点の範囲）が収まるように合わせる（配置が動いているあいだは滑らかに追う）。
/// まだ追っていれば true。
fn follow_fit(g: &mut GraphState, (fit_zoom, fit_pan): (f32, Vec2)) -> bool {
    if g.zoom <= 0.0 {
        g.zoom = fit_zoom;
        g.fit = true;
    }
    if !g.fit {
        return false;
    }
    let dz = fit_zoom - g.zoom;
    let dp = fit_pan - g.pan;
    if dz.abs() > 1e-3 || dp.length() > 0.5 {
        g.zoom += dz * 0.25;
        g.pan += dp * 0.25;
        return true;
    }
    g.zoom = fit_zoom;
    g.pan = fit_pan;
    false
}

/// 今の表示での、点の画面の位置。
pub(super) fn to_screen(rect: egui::Rect, g: &GraphState, pos: &[(f32, f32)]) -> Vec<Pos2> {
    let origin = rect.center() + g.pan;
    pos.iter()
        .map(|&(x, y)| origin + Vec2::new(x, y) * g.zoom)
        .collect()
}

/// 点と線の強調。ホバー（無ければ選んだ点）とつながる点を浮かび上がらせる。
fn emphasis(
    area: &Area,
    g: &GraphState,
    built: &Built,
    hovered: Option<usize>,
    branch: Option<HashSet<usize>>,
) -> Emphasis {
    let graph = &built.graph;
    let selected = g.selected.as_ref().and_then(|k| graph.index_of(k));
    Emphasis {
        hovered,
        selected,
        picked: g.picks.iter().filter_map(|k| graph.index_of(k)).collect(),
        branch,
        hover_dim: area.painter.ctx().animate_value_with_time(
            area.response.id.with("dim"),
            if hovered.is_some() { 1.0 } else { 0.0 },
            0.18,
        ),
        lit: lit_nodes(&built.neighbors, hovered.or(selected)),
    }
}

/// 論文がまだ無いときの案内。
fn empty_message(area: &Area) {
    area.painter.text(
        area.rect.center(),
        Align2::CENTER_CENTER,
        "まだ論文がありません。論文を読んで「＋ 読んでいる論文を出す」か、\n検索結果の「＋ 論文グラフに追加」で加えてください",
        FontId::proportional(crate::theme::body()),
        area.p.weak,
    );
}

/// 図の隅の、点を省いた知らせと論文の数。
fn notes(area: &Area, graph: &PaperGraph) {
    let (rect, painter, p) = (area.rect, area.painter, area.p);
    if graph.truncated {
        painter.text(
            rect.left_bottom() + Vec2::new(10.0, -8.0),
            Align2::LEFT_BOTTOM,
            "点が多すぎるため、一部の引用を省いています（引用を畳むと出ます）",
            FontId::proportional(crate::theme::caption()),
            p.weak,
        );
    }
    let count = graph.nodes.len() - 1;
    painter.text(
        rect.right_top() + Vec2::new(-10.0, 8.0),
        Align2::RIGHT_TOP,
        format!("{count} 本"),
        FontId::proportional(crate::theme::caption()),
        p.weak,
    );
}
