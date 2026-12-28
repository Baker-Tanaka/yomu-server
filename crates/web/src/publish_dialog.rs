//! 公開の確認（#104）: 論文ライブラリの検索結果・見た論文・PDF の「👥 公開する…」から開き、
//! 公開の範囲（全員か、選んだ共有グループだけ）とひとことを選んでから公開する。
//! 読む画面の 🔗 のメニューと同じ範囲の部品（members_view::share_scope）を使う。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::publish::{PublishKind, SharePut};

use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// ひとことの長さの上限（サーバーと同じ）
const NOTE_MAX_CHARS: usize = 200;

thread_local! {
    static PENDING: RefCell<Option<SharePut>> = const { RefCell::new(None) };
}

/// 公開の確認を開く（範囲は前に選んだものを引き継ぐ）。
pub fn open(req: SharePut) {
    PENDING.with(|p| *p.borrow_mut() = Some(req));
}

/// 確認の画面（毎フレーム呼ぶ。開いていなければ何もしない）。
pub fn show(this: &SharedRef, ctx: &egui::Context, p: &Palette) {
    let Some(mut req) = PENDING.with(|p| p.borrow().clone()) else {
        return;
    };
    let mut close = false;
    let mut send = None;
    let modal = egui::Modal::new(egui::Id::unique("publish_dialog")).show(ctx, |ui| {
        let screen = ui.ctx().content_rect().width();
        ui.set_width((screen - 48.0).clamp(240.0, 440.0));
        ui.label(
            RichText::new("\u{E4D6} 公開する")
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        let what = match req.kind {
            PublishKind::Pdf => "PDF",
            _ => "論文",
        };
        ui.label(
            RichText::new(format!("{what}: {}", req.title))
                .size(crate::theme::body())
                .color(p.text),
        );
        ui.label(
            RichText::new(
                "論文ライブラリの「共有された論文」に、あなたの名前で並べます。あとで取り消せます",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
        ui.add_space(6.0);
        let (groups, scope_ok) = crate::members_view::share_scope(ui, p);
        if crate::members_view::cached_groups().is_empty() {
            ui.label(
                RichText::new("公開の範囲: このサーバーにログインできる全員")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
        let options = crate::governance_view::share_options(
            ui,
            p,
            crate::members_view::policy_of(&groups),
            req.kind == PublishKind::Pdf,
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("ひとこと（任意）")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.add(
            crate::text_field::TextField::singleline(&mut req.note)
                .char_limit(NOTE_MAX_CHARS)
                .hint_text("例: 輪講で読む論文です")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "\u{E4D6} 公開する", scope_ok).clicked() {
                let mut out = req.clone();
                out.groups = groups.clone();
                out.listed = true;
                out.days = options.days;
                out.meta_only = options.meta_only;
                send = Some(out);
            }
            if theme::subtle_button(ui, "やめる").clicked() {
                close = true;
            }
        });
    });
    if let Some(out) = send {
        crate::library_view::publish(this, ctx, out);
        close = true;
    }
    if close || modal.should_close() {
        PENDING.with(|p| *p.borrow_mut() = None);
    } else {
        // 入力中のひとことを残す
        PENDING.with(|p| *p.borrow_mut() = Some(req));
    }
}
