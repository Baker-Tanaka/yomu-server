//! 情報の区分（論文・PDF ごと）と、共有のしかた（期限・題名だけ・グループごとの決まり）の部品。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::governance::{MAX_SHARE_DAYS, Secrecy, SharePolicy};

use crate::theme::{self, Palette};

/// 公開するときに選んだ、期限と渡し方。
#[derive(Debug, Clone, Copy, Default)]
pub struct ShareOptions {
    pub days: Option<i64>,
    pub meta_only: bool,
}

thread_local! {
    static OPTIONS: RefCell<ShareOptions> = const {
        RefCell::new(ShareOptions { days: None, meta_only: false })
    };
    static MESSAGE: RefCell<Option<(String, bool, String)>> = const { RefCell::new(None) };
}

fn colors(p: &Palette, s: Secrecy) -> (egui::Color32, egui::Color32) {
    match s {
        Secrecy::Public => (p.ok, p.ok.gamma_multiply(0.12)),
        Secrecy::Internal => (p.accent, p.accent_soft),
        Secrecy::Confidential | Secrecy::Secret => (p.error, p.error.gamma_multiply(0.12)),
    }
}

/// 区分の印。付いていなければ何も出さない。
pub fn secrecy_chip(ui: &mut egui::Ui, p: &Palette, level: Option<Secrecy>) {
    if let Some(l) = level {
        let (fg, bg) = colors(p, l);
        theme::chip(ui, l.label(), fg, bg).on_hover_text(l.hint());
    }
}

/// 区分を選ぶメニュー（タグの行の終わりに置く）。
pub fn secrecy_menu(ui: &mut egui::Ui, p: &Palette, key: &str, level: Option<Secrecy>) {
    secrecy_chip(ui, p, level);
    let r = ui.menu_button(
        RichText::new("区分").size(theme::caption()).color(p.weak),
        |ui| {
            ui.set_max_width(300.0);
            for s in Secrecy::ALL {
                if ui
                    .selectable_label(level == Some(s), s.label())
                    .on_hover_text(s.hint())
                    .clicked()
                {
                    set(ui.ctx(), key, Some(s));
                    ui.close();
                }
                ui.label(RichText::new(s.hint()).size(theme::caption()).color(p.weak));
            }
            ui.separator();
            if ui.button("区分を外す").clicked() {
                set(ui.ctx(), key, None);
                ui.close();
            }
        },
    );
    theme::named(r.response, "情報の区分").on_hover_text("情報の区分。共有できる範囲が決まります");
    let message = MESSAGE.with(|m| m.borrow().clone()).filter(|m| m.0 == key);
    if let Some((_, ok, text)) = message {
        ui.label(
            RichText::new(text)
                .size(theme::caption())
                .color(if ok { p.ok } else { p.error }),
        );
    }
}

fn set(ctx: &egui::Context, key: &str, level: Option<Secrecy>) {
    let (ctx, key) = (ctx.clone(), key.to_string());
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::put_secrecy(&key, level).await;
        crate::outbound::invalidate();
        let message = match r {
            Err(e) => Some((false, e)),
            Ok(s) if s.revoked > 0 => Some((
                true,
                format!(
                    "この区分では許されない共有を {} 件取り消しました",
                    s.revoked
                ),
            )),
            Ok(s) if s.effective != s.mine => Some((
                true,
                "同じ PDF を持つ人が付けた、より厳しい区分が効いています".to_string(),
            )),
            Ok(_) => None,
        };
        MESSAGE.with(|m| *m.borrow_mut() = message.map(|(ok, t)| (key, ok, t)));
        crate::mylib_view::mark_stale();
        ctx.request_repaint();
    });
}

/// 公開するときの期限と渡し方を選ぶ。`policy` は選んだ範囲の決まり（それより緩くはできない）。
pub fn share_options(
    ui: &mut egui::Ui,
    p: &Palette,
    policy: SharePolicy,
    is_pdf: bool,
) -> ShareOptions {
    let mut o = OPTIONS.with(|o| *o.borrow());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("期限").size(theme::caption()).color(p.weak));
        for (days, label) in [
            (None, "なし"),
            (Some(7), "7 日"),
            (Some(30), "30 日"),
            (Some(90), "90 日"),
        ] {
            // 決まりより長いものは選べない
            let allowed = policy.days(days) == days;
            ui.add_enabled_ui(allowed, |ui| {
                ui.selectable_value(&mut o.days, days, label);
            });
        }
        if policy.max_days > 0 {
            ui.label(
                RichText::new(format!("この範囲は {} 日まで", policy.max_days))
                    .size(theme::caption())
                    .color(p.weak),
            );
        }
    });
    if is_pdf {
        ui.add_enabled_ui(!policy.meta_only, |ui| {
            let mut on = o.meta_only || policy.meta_only;
            if ui
                .checkbox(
                    &mut on,
                    "題名とひとことだけを見せる（PDF の中身は渡さない）",
                )
                .changed()
            {
                o.meta_only = on;
            }
        });
        if o.days.is_some() || policy.max_days > 0 {
            ui.label(
                RichText::new("期限が過ぎると、受け取った人もこの PDF を開けなくなります")
                    .size(theme::caption())
                    .color(p.weak),
            );
        }
    }
    OPTIONS.with(|s| *s.borrow_mut() = o);
    ShareOptions {
        days: policy.days(o.days),
        meta_only: is_pdf && (o.meta_only || policy.meta_only),
    }
}

/// 共有の決まりを直す欄。変わったら新しい決まりを返す。
pub fn policy_editor(
    ui: &mut egui::Ui,
    p: &Palette,
    id: impl std::hash::Hash + std::fmt::Debug,
    current: SharePolicy,
) -> Option<SharePolicy> {
    let mut next = current;
    ui.push_id(id, |ui| {
        theme::switch_row(
            ui,
            &mut next.meta_only,
            "PDF の中身は共有しない",
            Some("題名・ひとこと・タグだけを見せます。すでに公開したものにも、これから開く人から効きます"),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("共有の期限の上限");
            for (d, label) in [(0, "決めない"), (7, "7 日"), (30, "30 日"), (90, "90 日"), (MAX_SHARE_DAYS, "1 年")] {
                ui.selectable_value(&mut next.max_days, d, label);
            }
        });
        ui.label(
            RichText::new("期限の上限は、これから公開するものに効きます")
                .size(theme::caption())
                .color(p.weak),
        );
    });
    (next != current).then_some(next)
}
