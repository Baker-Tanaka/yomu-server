//! 論文グラフ（#81）の図への入力: ドラッグ（点・全体）・ホイールとピンチの拡大縮小・クリックでの選択。

use eframe::egui::{self, Pos2, Vec2};
use paper_reader_shared::paper_graph::{PaperGraph, nearest_node, pan_for_zoom_at, toggle_pick};

use super::canvas::to_screen;
use super::{Built, GraphState, MAX_ZOOM, MIN_ZOOM};

/// 点を選べる距離（画面の px）
const HIT_RADIUS: f32 = 14.0;

/// このフレームの操作を反映する前の、点の画面の位置と表示（当たり判定と、画面 → グラフの座標に使う）。
pub(super) struct HitMap {
    points: Vec<Pos2>,
    origin: Pos2,
    zoom: f32,
}

impl HitMap {
    pub(super) fn new(rect: egui::Rect, g: &GraphState, pos: &[(f32, f32)]) -> Self {
        Self {
            points: to_screen(rect, g, pos),
            origin: rect.center() + g.pan,
            zoom: g.zoom,
        }
    }

    /// 画面の位置 `at` にある点。
    pub(super) fn nearest(&self, at: Pos2) -> Option<usize> {
        let points = self.points.iter().map(|s| (s.x, s.y));
        nearest_node(points, (at.x, at.y), HIT_RADIUS)
    }
}

/// 点をつかんで動かす。点の無いところをドラッグしたら全体を動かす。
pub(super) fn drag(
    response: &egui::Response,
    hits: &HitMap,
    g: &mut GraphState,
    built: &mut Built,
) {
    if response.drag_started() {
        g.dragging = response
            .interact_pointer_pos()
            .and_then(|at| hits.nearest(at));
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
                let w = (at - hits.origin) / hits.zoom;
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
}

/// ホイール・ピンチで、指の位置（`pointer` は図の真ん中から）を中心に拡大縮小する。
pub(super) fn zoom(ui: &egui::Ui, pointer: Vec2, g: &mut GraphState, wheel_zoom: bool) {
    let (pinch, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
    let scroll = if wheel_zoom { scroll } else { 0.0 };
    let factor = pinch * (scroll / 400.0).exp();
    if (factor - 1.0).abs() > 1e-4 {
        let new_zoom = (g.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        g.pan = pan_for_zoom_at(pointer.into(), g.pan.into(), g.zoom, new_zoom).into();
        g.zoom = new_zoom;
        g.fit = false;
    }
}

/// クリックで点を選ぶ。Shift／⌘＋クリックか「☑ 複数選ぶ」なら足す・外す。
/// ふつうは選び直す（何もないところなら選ぶのをやめる）。
pub(super) fn click(
    ui: &egui::Ui,
    response: &egui::Response,
    hits: &HitMap,
    g: &mut GraphState,
    graph: &PaperGraph,
) {
    let additive = g.multi || ui.input(|i| i.modifiers.shift || i.modifiers.command);
    let hit = response
        .interact_pointer_pos()
        .and_then(|at| hits.nearest(at));
    match hit {
        Some(i) => {
            let key = graph.nodes[i].key.clone();
            g.picks = if additive {
                toggle_pick(&g.picks, &key)
            } else {
                vec![key.clone()]
            };
            g.selected = Some(key);
        }
        None if !additive => {
            g.selected = None;
            g.picks.clear();
        }
        None => {}
    }
}
