//! 論文グラフ（#81）を描く部品: 全体を収める表示・点の形と色・題名の置き方・右下の操作ボタン。

use eframe::egui::{self, Align2, Color32, FontId, Pos2, RichText, Stroke, Vec2};
use paper_reader_shared::paper_graph::NodeKind;

use super::{CONTROL_SIZE, CONTROL_ZOOM_STEP, GraphState, MAX_ZOOM, MIN_ZOOM};
use crate::theme::{self, Palette};

/// 全体を収める拡大率と移動（0 番のハブは除く）。
pub(super) fn fit_view(rect: egui::Rect, pos: &[(f32, f32)]) -> (f32, Vec2) {
    let pts = pos.get(1..).unwrap_or(&[]);
    if pts.is_empty() {
        return (1.0, Vec2::ZERO);
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in pts {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    // 題名と点の大きさの分を空ける
    let margin_x = (rect.width() * 0.22).min(90.0);
    let margin_y = 48.0;
    let zoom_x = (rect.width() - margin_x * 2.0).max(40.0) / (x1 - x0).max(1.0);
    let zoom_y = (rect.height() - margin_y * 2.0).max(40.0) / (y1 - y0).max(1.0);
    let zoom = zoom_x.min(zoom_y).clamp(MIN_ZOOM, 1.4);
    let center = Vec2::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    (zoom, -center * zoom)
}

/// 点の大きさと色。線の多い点ほど大きくする（Obsidian のグラフビューのように）。
pub(super) fn node_style(
    p: &Palette,
    kind: &NodeKind,
    expanded: bool,
    has_id: bool,
    degree: usize,
) -> (f32, Color32) {
    let r = (3.5 + 1.3 * (degree as f32).sqrt()).min(13.0);
    match kind {
        NodeKind::Hub => (0.0, Color32::TRANSPARENT),
        NodeKind::Tree => (r.max(8.0), p.accent),
        NodeKind::Seed => (r.max(8.0), p.accent.gamma_multiply(0.85)),
        NodeKind::Suggestion { .. } => (r.max(6.0), p.accent.gamma_multiply(0.7)),
        NodeKind::Cited if expanded => (r.max(7.0), p.accent),
        NodeKind::Cited if has_id => (r, p.text.gamma_multiply(0.75)),
        NodeKind::Cited => (r.min(5.0), p.weak.gamma_multiply(0.6)),
    }
}

/// 色を薄くする（周りを浮かび上がらせるとき、関係のない点と線に使う）。
pub(super) fn faded(c: Color32, t: f32) -> Color32 {
    c.gamma_multiply(1.0 - 0.82 * t)
}

/// 点線を描く。
pub(super) fn dashed(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke) {
    painter.extend(egui::Shape::dashed_line(&[a, b], stroke, 5.0, 4.0));
}

/// 置こうとしている題名。
pub(super) struct LabelCandidate {
    pub(super) priority: (bool, bool, bool, bool, bool, usize),
    /// 題名の上の真ん中（点の下）
    pub(super) at: Pos2,
    pub(super) text: String,
    pub(super) size: f32,
    pub(super) color: Color32,
    /// 下地の濃さ（題名と一緒に薄くする）
    pub(super) backdrop: f32,
}

/// 題名を大事な順に置き、先に置いたものと重なるものは出さない。読みやすいよう、カードの色の下地を敷く。
pub(super) fn draw_labels(
    painter: &egui::Painter,
    p: &Palette,
    mut labels: Vec<LabelCandidate>,
    dots: &[(Pos2, f32)],
) {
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
        // 触れている・選んだ・保存した論文の題名は、点に重なっても出す
        let (focused, selected, main, ..) = l.priority;
        let covers = |(at, r): &(Pos2, f32)| rect.distance_to_pos(*at) < *r;
        if !(focused || selected || main) && dots.iter().any(covers) {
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
pub(super) fn zoom_controls(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    p: &Palette,
    g: &mut GraphState,
) -> bool {
    let mut fit = false;
    // 指で押す画面では、隣のボタンと重ならない大きさにする
    let side = CONTROL_SIZE.max(theme::min_touch());
    let size = Vec2::splat(side);
    let buttons: [(&str, &str); 3] = [
        ("＋", "拡大（ホイール・ピンチでも）"),
        ("−", "縮小"),
        ("\u{E1D0}", "全体を表示"),
    ];
    for (k, (label, tip)) in buttons.into_iter().enumerate() {
        // 狭い画面では図を隠しにくいよう、下の端に横に並べる
        let from_end = (3 - k) as f32 * side + (2 - k) as f32 * 4.0;
        let min = if theme::is_mobile() {
            rect.right_bottom() - Vec2::new(8.0 + from_end, 8.0 + side)
        } else {
            rect.right_bottom() - Vec2::new(10.0 + side, 10.0 + from_end)
        };
        let r = egui::Rect::from_min_size(min, size);
        let resp = ui
            .put(
                r,
                egui::Button::new(
                    RichText::new(label)
                        .size(crate::theme::body())
                        .color(p.text),
                )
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
