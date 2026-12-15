//! 読み進めた道すじ（#72）の表示。ヘッダーの 🌿 のメニューと、論文ライブラリの論文グラフの画面で使う。
//! 保存して整理する「🕸 論文グラフ」とは別のもの（#78 で呼び名を分け、#81 で論文ツリーを論文グラフにまとめた）。
//!
//! #85 で線路の図にした: 左に深さごとの線路を引き、論文を開いた順の番号の丸で置いて、親から子へ曲線でつなぐ。
//! 今の論文は塗りつぶした丸と輪、引用から開いた枝は点線、読み始めた論文は緑の丸。右に題名を並べ、押すとその論文へ移る。

use eframe::egui::{self, Color32, Pos2, RichText, Stroke};
use paper_reader_shared::trail::{RailRow, Trail};

use crate::theme::Palette;

/// 1 行の題名の長さ（文字数）
const TITLE_CHARS: usize = 48;
/// 線路 1 本の幅（px）。深いときは [`MAX_GUTTER`] に収まるよう狭める
const LANE: f32 = 20.0;
const MAX_GUTTER: f32 = 150.0;
/// 丸の半径（px）
const NODE_R: f32 = 9.0;
/// 1 行の高さ（px）
const ROW_H: f32 = 28.0;

/// 道すじを描く。押した論文の番号を返す。`extra` は行の右に足す部品（ライブラリの「＋ 論文グラフへ」など）。
pub fn tree(
    ui: &mut egui::Ui,
    p: &Palette,
    trail: &Trail,
    mut extra: impl FnMut(&mut egui::Ui, usize),
) -> Option<usize> {
    let rows = trail.rail_rows();
    let lanes = rows.iter().map(|r| r.depth + 1).max().unwrap_or(1) as f32;
    let lane = LANE.min(MAX_GUTTER / lanes);
    let gutter = lane * lanes + NODE_R;
    let current = trail.current();
    let mut clicked = None;
    let mut centers: Vec<Pos2> = Vec::with_capacity(rows.len());
    for row in &rows {
        let i = row.node;
        let node = &trail.nodes()[i];
        let is_current = Some(i) == current;
        ui.horizontal(|ui| {
            ui.set_min_height(ROW_H);
            let (gutter_rect, _) =
                ui.allocate_exact_size(egui::vec2(gutter, ROW_H), egui::Sense::hover());
            centers.push(Pos2::new(
                gutter_rect.left() + lane * (row.depth as f32 + 0.5),
                gutter_rect.center().y,
            ));
            let mut title: String = node.title.chars().take(TITLE_CHARS).collect();
            if node.title.chars().count() > TITLE_CHARS {
                title.push('…');
            }
            let text =
                RichText::new(title)
                    .size(12.5)
                    .color(if is_current { p.strong } else { p.text });
            let text = if is_current { text.strong() } else { text };
            if ui
                .add(egui::Button::selectable(is_current, text))
                .on_hover_text(hover_text(row, node.via_citation, is_current, &node.title))
                .clicked()
                && !is_current
            {
                clicked = Some(i);
            }
            extra(ui, i);
        });
    }
    let painter = ui.painter();
    for (r, row) in rows.iter().enumerate() {
        if let Some(pr) = row.parent_row {
            let via = trail.nodes()[row.node].via_citation;
            edge(painter, centers[pr], centers[r], via, p);
        }
    }
    for (r, row) in rows.iter().enumerate() {
        let node = &trail.nodes()[row.node];
        let style = NodeStyle::of(row, node.via_citation, Some(row.node) == current, p);
        draw_node(painter, centers[r], row.step, style, p);
    }
    clicked
}

fn hover_text(row: &RailRow, via_citation: bool, is_current: bool, title: &str) -> String {
    let kind = if is_current {
        "いま読んでいる論文"
    } else if via_citation {
        "引用（参考文献）から読み進めた論文"
    } else if row.parent_row.is_some() {
        "読み進めた論文"
    } else {
        "読み始めた論文"
    };
    format!("{} 番目に開いた・{kind}\n{title}", row.step)
}

/// 親の丸から子の丸へ: 親の線路を下り、子の線路へ曲がる。引用から開いた枝は点線。
fn edge(painter: &egui::Painter, from: Pos2, to: Pos2, via_citation: bool, p: &Palette) {
    let color = if via_citation {
        p.sentence
    } else {
        p.accent.gamma_multiply(0.7)
    };
    let stroke = Stroke::new(2.0, color);
    let bend = (to.y - from.y).min(ROW_H);
    let corner = Pos2::new(from.x, to.y - bend);
    let curve = egui::epaint::CubicBezierShape::from_points_stroke(
        [corner, Pos2::new(from.x, to.y), Pos2::new(from.x, to.y), to],
        false,
        Color32::TRANSPARENT,
        stroke,
    );
    let mut points = vec![from];
    points.extend(curve.flatten(Some(0.5)));
    if via_citation {
        painter.extend(egui::Shape::dashed_line(&points, stroke, 4.0, 3.0));
    } else {
        painter.add(egui::Shape::line(points, stroke));
    }
}

#[derive(Clone, Copy)]
struct NodeStyle {
    fill: Color32,
    stroke: Color32,
    text: Color32,
    ring: bool,
}

impl NodeStyle {
    fn of(row: &RailRow, via_citation: bool, is_current: bool, p: &Palette) -> Self {
        if is_current {
            Self {
                fill: p.accent,
                stroke: p.accent,
                text: p.on_accent,
                ring: true,
            }
        } else if row.parent_row.is_none() {
            Self {
                fill: p.ok,
                stroke: p.ok,
                text: p.on_accent,
                ring: false,
            }
        } else if via_citation {
            Self {
                fill: p.card,
                stroke: p.sentence,
                text: p.sentence,
                ring: false,
            }
        } else {
            Self {
                fill: p.card,
                stroke: p.accent,
                text: p.accent,
                ring: false,
            }
        }
    }
}

fn draw_node(painter: &egui::Painter, at: Pos2, step: usize, s: NodeStyle, p: &Palette) {
    if s.ring {
        painter.circle_stroke(
            at,
            NODE_R + 3.5,
            Stroke::new(2.0, p.accent.gamma_multiply(0.45)),
        );
    }
    painter.circle(at, NODE_R, s.fill, Stroke::new(2.0, s.stroke));
    let size = if step >= 100 { 8.0 } else { 10.5 };
    painter.text(
        at,
        egui::Align2::CENTER_CENTER,
        step.to_string(),
        egui::FontId::proportional(size),
        s.text,
    );
}

/// 道すじの上に出す説明（凡例）。
pub fn legend(ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal_wrapped(|ui| {
        let items = [
            (p.accent, p.accent, "いま読んでいる"),
            (p.ok, p.ok, "読み始めた"),
            (p.card, p.accent, "読み進めた"),
            (p.card, p.sentence, "引用から（点線）"),
        ];
        for (fill, stroke, label) in items {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter()
                .circle(rect.center(), 5.0, fill, Stroke::new(1.5, stroke));
            ui.label(RichText::new(label).size(11.5).color(p.weak));
        }
    });
    ui.label(
        RichText::new("丸の番号は開いた順。題名を押すとその論文へ移ります（リロードで消えます）")
            .size(11.5)
            .color(p.weak),
    );
}

/// 道すじを PNG で保存するボタン（#78）。押したときだけ結果（失敗なら画面に出す文）を返す。
pub fn save_png_button(ui: &mut egui::Ui, trail: &Trail) -> Option<Result<(), String>> {
    if !ui
        .small_button("🖼 PNG で保存")
        .on_hover_text("読み進めた道すじを画像（PNG）にして保存します")
        .clicked()
    {
        return None;
    }
    let lines = paper_reader_shared::tree_image::trail_lines(trail);
    let name =
        paper_reader_shared::tree_image::file_name("reading-trail", &crate::tree_png::today());
    Some(crate::tree_png::save("🌿 読み進めた道すじ", &lines, &name))
}
