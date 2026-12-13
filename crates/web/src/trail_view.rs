//! 読み進めた道すじ（#72）の木の表示。ヘッダーの 🌿 のメニューと、論文ライブラリのツリー画面で使う。
//!
//! 1 行 1 論文で、深さで字下げする。今の論文は ●、引用から開いた枝は 📎、ほかの枝は ↳。押すとその論文へ移る。

use eframe::egui::{self, RichText};
use paper_reader_shared::trail::Trail;

use crate::theme::Palette;

/// 1 行の題名の長さ（文字数）
const TITLE_CHARS: usize = 48;
/// 1 段の字下げ（px）
const INDENT: f32 = 14.0;

/// 木を描く。押した論文の番号を返す。`extra` は行の右に足す部品（ライブラリの「＋ ツリーへ」など）。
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

/// 木の上に出す説明（凡例）。
pub fn legend(ui: &mut egui::Ui, p: &Palette) {
    ui.label(
        RichText::new("● いま読んでいる　📎 引用から読み進めた　↳ 読み進めた（押すと移ります。リロードで消えます）")
            .size(11.5)
            .color(p.weak),
    );
}
