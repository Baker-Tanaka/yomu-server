//! 操作の記録（⚙ → アカウント管理。Web アプリのアドミンだけ）。
//! しぼり込んで新しい順に見て、同じ条件で CSV に書き出す。残す日数もここで決める。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::governance::{
    AUDIT_ACTIONS, AuditEntry, AuditQuery, AuditResponse, AuditSettings, MAX_AUDIT_DAYS,
    MIN_AUDIT_DAYS, audit_label,
};

use crate::theme::{self, Palette};

#[derive(Default)]
struct Audit {
    query: AuditQuery,
    items: Vec<AuditEntry>,
    more: bool,
    keep_days: i64,
    loading: bool,
    requested: bool,
    /// 送った要求の番号（しぼり込みを変えたあとの、古い応答を捨てる）
    seq: u64,
    message: Option<(bool, String)>,
}

thread_local! {
    static AUDIT: RefCell<Audit> = RefCell::new(Audit::default());
}

fn with<R>(f: impl FnOnce(&mut Audit) -> R) -> R {
    AUDIT.with(|a| f(&mut a.borrow_mut()))
}

/// 読む。`more` なら、いま出している続き。
fn load(ctx: &egui::Context, more: bool) {
    let (q, seq) = with(|a| {
        a.loading = true;
        a.requested = true;
        a.seq += 1;
        let before = if more {
            a.items.last().map_or(0, |i| i.id)
        } else {
            0
        };
        (
            AuditQuery {
                before,
                ..a.query.clone()
            },
            a.seq,
        )
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_audit(&q).await;
        with(|a| {
            if a.seq == seq {
                a.loading = false;
                apply(a, r, more);
            }
        });
        ctx.request_repaint();
    });
}

fn apply(a: &mut Audit, r: Result<AuditResponse, String>, more: bool) {
    match r {
        Ok(r) => {
            if !more {
                a.items.clear();
            }
            a.items.extend(r.items);
            a.more = r.more;
            a.keep_days = r.settings.keep_days;
            a.message = None;
        }
        Err(e) => a.message = Some((false, format!("読み込めませんでした: {e}"))),
    }
}

fn save_days(ctx: &egui::Context, keep_days: i64) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::put_audit_settings(&AuditSettings { keep_days }).await;
        with(|a| match r {
            Ok(s) => {
                a.keep_days = s.keep_days;
                a.message = Some((true, "残す日数を保存しました".into()));
            }
            Err(e) => a.message = Some((false, e)),
        });
        ctx.request_repaint();
    });
}

pub fn show(ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    if !with(|a| a.requested) {
        load(&ctx, false);
    }
    theme::section_title(ui, "\u{E198} 操作の記録");
    caption(
        ui,
        p,
        "誰が・いつ・何を開き、共有し、取り込み、削除したかを残します。選んだ文章・質問・解説の中身は残しません",
    );
    filters(ui, &ctx);
    if let Some((ok, m)) = with(|a| a.message.clone()) {
        ui.label(RichText::new(m).color(if ok { p.ok } else { p.error }));
    }
    let (items, loading, more) = with(|a| (a.items.clone(), a.loading, a.more));
    if items.is_empty() && !loading {
        caption(ui, p, "この条件の記録はありません");
    }
    for i in &items {
        row(ui, p, i);
    }
    ui.horizontal(|ui| {
        if loading {
            ui.spinner();
            ui.label(RichText::new("読み込み中…").color(p.weak));
        } else if more && theme::subtle_button(ui, "続きを出す").clicked() {
            load(&ctx, true);
        }
    });
    ui.separator();
    keep_days_row(ui, p, &ctx);
}

fn filters(ui: &mut egui::Ui, ctx: &egui::Context) {
    let mut q = with(|a| a.query.clone());
    let before = q.clone();
    let mut go = false;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("audit_action")
            .selected_text(if q.action.is_empty() {
                "すべての操作"
            } else {
                audit_label(&q.action)
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut q.action, String::new(), "すべての操作");
                for (key, label) in AUDIT_ACTIONS {
                    ui.selectable_value(&mut q.action, (*key).to_string(), *label);
                }
            });
        for (text, hint) in [(&mut q.user, "利用者名"), (&mut q.q, "対象に含む文字")] {
            let r = theme::add_text_edit(
                ui,
                crate::text_field::TextField::singleline(text)
                    .hint_text(hint)
                    .char_limit(100)
                    .desired_width(130.0),
            );
            go |= r.lost_focus();
        }
        go |= theme::secondary_button(ui, "しぼり込む").clicked();
        if theme::subtle_button(ui, "CSV に書き出す").clicked() {
            ctx.open_url(egui::OpenUrl::same_tab(crate::api::audit_csv_url(&q)));
        }
    });
    let changed_action = q.action != before.action;
    with(|a| a.query = q);
    if go || changed_action {
        load(ctx, false);
    }
}

fn row(ui: &mut egui::Ui, p: &Palette, i: &AuditEntry) {
    ui.horizontal_wrapped(|ui| {
        caption(ui, p, &crate::app::format_time(i.at));
        let user = if i.user.is_empty() { "—" } else { &i.user };
        ui.label(RichText::new(user).strong().color(p.strong));
        theme::chip(ui, audit_label(&i.action), p.accent, p.accent_soft);
        if i.status >= 400 {
            theme::chip(
                ui,
                &format!("失敗 {}", i.status),
                p.error,
                p.error.gamma_multiply(0.12),
            );
        }
        ui.label(
            RichText::new(&i.target)
                .size(theme::caption())
                .color(p.text),
        );
    });
}

fn keep_days_row(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    ui.horizontal_wrapped(|ui| {
        ui.label("残す日数");
        let mut days = with(|a| a.keep_days).max(MIN_AUDIT_DAYS);
        if ui
            .add(egui::DragValue::new(&mut days).range(MIN_AUDIT_DAYS..=MAX_AUDIT_DAYS))
            .changed()
        {
            with(|a| a.keep_days = days);
        }
        if theme::secondary_button(ui, "保存").clicked() {
            save_days(ctx, days);
        }
    });
    caption(
        ui,
        p,
        "この日数より古い記録は自動で消えます。短くすると、すぐに消えます",
    );
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}
