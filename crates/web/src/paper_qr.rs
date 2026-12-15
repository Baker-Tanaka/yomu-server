//! 論文の QR（#95）: 読んでいる論文のリンクを QR にして見せる。
//!
//! - 中身はこのアプリの論文のリンク（`<origin>/?paper=<論文の URL>`）。iPhone のカメラで読めばそのまま開け、
//!   別の Yomu サーバーの「📷 QR で論文を開く」（qr_scan.rs）で読めば、論文の URL を取り出してそのサーバーで開く
//! - Issue の QR（issue_qr_view.rs）と同じ描き方（白地に黒、まわりに余白）。リンクは短いので 1 枚で足りる

use std::cell::RefCell;

use eframe::egui::{self, RichText};

use crate::theme::{self, Palette};

/// QR の 1 辺の上限（px）
const QR_MAX: f32 = 320.0;

struct Shown {
    title: String,
    link: String,
    code: Result<(usize, Vec<bool>), String>,
}

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

/// `link` の QR を見せる。
pub fn open(link: &str, title: &str) {
    let code = crate::issue_qr_view::qr_matrix(link);
    SHOWN.with(|s| {
        *s.borrow_mut() = Some(Shown {
            title: title.to_string(),
            link: link.to_string(),
            code,
        });
    });
}

/// 見せている QR の画面（毎フレーム呼ぶ。見せていなければ何もしない）。
pub fn show(ctx: &egui::Context, p: &Palette) {
    let mut close = false;
    SHOWN.with(|s| {
        let s = s.borrow();
        let Some(shown) = s.as_ref() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::unique("paper_qr")).show(ctx, |ui| {
            let screen = ui.ctx().content_rect().width();
            ui.set_max_width((screen - 64.0).clamp(200.0, QR_MAX + 40.0));
            ui.label(
                RichText::new("📱 論文の QR")
                    .size(15.0)
                    .strong()
                    .color(p.strong),
            );
            ui.label(RichText::new(&shown.title).size(12.5).color(p.text));
            ui.label(
                RichText::new(
                    "iPhone のカメラで読むと、このサーバーでこの論文を開きます。別の Yomu サーバーでは「論文」タブの「📷 QR で論文を開く」で読んでください。",
                )
                .size(12.0)
                .color(p.weak),
            );
            ui.add_space(6.0);
            match &shown.code {
                Ok((width, dark)) => {
                    let side = ui.available_width().min(QR_MAX);
                    crate::issue_qr_view::draw_qr(ui, side, *width, dark);
                }
                Err(e) => {
                    ui.label(RichText::new(e).color(p.error));
                }
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(&shown.link)
                    .size(11.0)
                    .monospace()
                    .color(p.weak),
            );
            ui.add_space(4.0);
            if theme::primary_button(ui, "閉じる", true).clicked() {
                close = true;
            }
        });
        if modal.should_close() {
            close = true;
        }
    });
    if close {
        SHOWN.with(|s| *s.borrow_mut() = None);
    }
}
