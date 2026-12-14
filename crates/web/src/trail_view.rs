//! 読み進めた道すじ（#72）の表示。ヘッダーの 🌿 のメニューと、論文ライブラリの論文グラフの画面で使う。
//! 保存して整理する「🕸 論文グラフ」とは別のもの（#78 で呼び名を分け、#81 で論文ツリーを論文グラフにまとめた）。
//!
//! 1 行 1 論文で、深さで字下げする。今の論文は ●、引用から開いた枝は 📎、ほかの枝は ↳。押すとその論文へ移る。

use eframe::egui::{self, RichText};
use paper_reader_shared::trail::Trail;

use crate::theme::Palette;

/// 1 行の題名の長さ（文字数）
const TITLE_CHARS: usize = 48;
/// 1 段の字下げ（px）
const INDENT: f32 = 14.0;

/// 道すじを描く。押した論文の番号を返す。`extra` は行の右に足す部品（ライブラリの「＋ 論文グラフへ」など）。
pub fn tree(
    ui: &mut egui::Ui,
    p: &Palette,
    trail: &Trail,
    mut extra: impl FnMut(&mut egui::Ui, usize),
) -> Option<usize> {
    let mut clicked = None;
    let current = trail.current();
    for (i, depth) in trail.order() {
        let node = &trail.nodes()[i];
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * INDENT);
            let (mark, tip) = if Some(i) == current {
                ("●", "いま読んでいる論文")
            } else if node.via_citation {
                ("📎", "引用（参考文献）から読み進めた論文")
            } else if node.parent.is_some() {
                ("↳", "読み進めた論文")
            } else {
                ("○", "読み始めた論文")
            };
            let color = if Some(i) == current { p.accent } else { p.weak };
            ui.label(RichText::new(mark).size(12.0).color(color))
                .on_hover_text(tip);
            let mut title: String = node.title.chars().take(TITLE_CHARS).collect();
            if node.title.chars().count() > TITLE_CHARS {
                title.push('…');
            }
            let text = RichText::new(title)
                .size(12.5)
                .color(if Some(i) == current { p.strong } else { p.text });
            if ui
                .add(egui::Button::selectable(Some(i) == current, text))
                .on_hover_text(&node.title)
                .clicked()
                && Some(i) != current
            {
                clicked = Some(i);
            }
            extra(ui, i);
        });
    }
    clicked
}

/// 道すじの上に出す説明（凡例）。
pub fn legend(ui: &mut egui::Ui, p: &Palette) {
    ui.label(
        RichText::new("● いま読んでいる　📎 引用から読み進めた　↳ 読み進めた（押すと移ります。リロードで消えます）")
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
