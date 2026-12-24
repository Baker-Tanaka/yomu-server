//! PC の論文グラフ・系統図の置き方（#120）: 操作の行 → 図 → 詳しい情報。
//!
//! ウィンドウが十分高ければ図を動かさず、詳しい情報だけを下でスクロールする。低ければ、スマホ（#116）と同じく
//! 図を先に置き（図 → 詳しい情報 → 操作の行）、ページごとスクロールする。高さの決まりは shared の `chrome::graph_page`。

use eframe::egui::{self, Id};
use paper_reader_shared::chrome::graph_page;

use crate::library_view::Action;

type Part<'a> = &'a mut dyn FnMut(&mut egui::Ui, &mut Vec<Action>);

/// `canvas` には図の高さと、ホイールで拡大縮小してよいか（ページごとスクロールするときは false）を渡す。
pub fn show(
    ui: &mut egui::Ui,
    salt: &str,
    actions: &mut Vec<Action>,
    header: Part<'_>,
    canvas: &mut dyn FnMut(&mut egui::Ui, f32, bool),
    details: Part<'_>,
) {
    let view_h = ui.available_height();
    // 操作の行の高さは描かないと分からないので、前のフレームの高さで決める
    let id = Id::unique(("graph_page_header", salt));
    let above = ui.data(|d| d.get_temp::<f32>(id));
    let page = graph_page(view_h, above.unwrap_or(0.0));
    let mut head = |ui: &mut egui::Ui, actions: &mut Vec<Action>| {
        let height = ui.scope(|ui| header(ui, actions)).response.rect.height();
        if above.is_none_or(|a| (a - height).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, height));
            ui.ctx().request_repaint();
        }
    };
    if page.scroll {
        egui::ScrollArea::vertical()
            .id_salt((salt, "page"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                canvas(ui, page.height, false);
                ui.add_space(8.0);
                details(ui, actions);
                head(ui, actions);
                ui.add_space(24.0);
            });
        return;
    }
    head(ui, actions);
    ui.add_space(6.0);
    canvas(ui, page.height, true);
    ui.add_space(8.0);
    egui::ScrollArea::vertical()
        .id_salt((salt, "details"))
        .auto_shrink([false, false])
        .show(ui, |ui| details(ui, actions));
}
