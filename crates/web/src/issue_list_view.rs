//! 💬 の画面の下の、送り先のリポジトリの Issue の一覧。行を押すと、その Issue の画面を新しいタブで開く。
//!
//! 一覧は開いたときに 1 回だけ読み、あとは「↻」「もっと見る」・絞り込みを変えたときだけ読む（自動では取りに行かない）。

use eframe::egui::{self, RichText};
use paper_reader_shared::issue::{IssueStateFilter, IssueSummary};

use crate::state::{self, IssueList, SharedRef};
use crate::theme::{self, Palette};

/// Issue の一覧（見出し・絞り込み・行・もっと見る）。
pub fn issue_list(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    let list = this.borrow().feedback.issues.clone();
    let mut filter = list.filter;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Issue の一覧")
                .size(crate::theme::body())
                .strong()
                .color(p.text),
        );
        theme::segmented(
            ui,
            &mut filter,
            &[
                (IssueStateFilter::Open, IssueStateFilter::Open.label()),
                (IssueStateFilter::Closed, IssueStateFilter::Closed.label()),
            ],
        );
        if theme::subtle_button(ui, "↻")
            .on_hover_text("読み直す")
            .clicked()
        {
            state::load_issues(this, ctx, filter, 1);
        }
    });
    if filter != list.filter {
        state::load_issues(this, ctx, filter, 1);
        return;
    }
    if !list.authenticated && list.page > 0 {
        ui.label(
            RichText::new(
                "認証なしで読みました（\u{E272} でアカウントを登録すると非公開のリポジトリも見られます）",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
    }
    for item in &list.items {
        issue_row(ui, p, item);
    }
    list_footer(this, ui, p, ctx, &list);
}

/// 読み込み中・エラー・空・もっと見る。
fn list_footer(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
    list: &IssueList,
) {
    if list.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("読み込んでいます…")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        });
        return;
    }
    if let Some(e) = &list.error {
        crate::app::notice(ui, p, &format!("Issue の一覧を読めませんでした: {e}"));
        return;
    }
    if list.page > 0 && list.items.is_empty() {
        let text = format!("{}の Issue はありません", list.filter.label());
        ui.label(
            RichText::new(text)
                .size(crate::theme::caption())
                .color(p.weak),
        );
    }
    if list.has_next && theme::subtle_button(ui, "もっと見る").clicked() {
        state::load_issues(this, ctx, list.filter, list.page + 1);
    }
}

/// 1 行（番号・題名・ラベル・作った人・日付・コメント数）。押すと Issue の画面を開く。
fn issue_row(ui: &mut egui::Ui, p: &Palette, item: &IssueSummary) {
    let resp = egui::Frame::new()
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 未解決は緑の ●、解決済みは灰色の「済」（フォントのサブセットにある字だけを使う）
            let (mark, color) = if item.open {
                ("●", p.ok)
            } else {
                ("済", p.weak)
            };
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{mark} #{} {}", item.number, item.title))
                        .size(crate::theme::body())
                        .color(color),
                )
                .wrap()
                .selectable(false),
            );
            ui.horizontal_wrapped(|ui| {
                let date = item.created_at.get(..10).unwrap_or(&item.created_at);
                let mut meta = format!("{date}  {}", item.author);
                if item.comments > 0 {
                    meta.push_str(&format!("  \u{E16C} {}", item.comments));
                }
                ui.label(
                    RichText::new(meta)
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                for l in &item.labels {
                    theme::chip(ui, l, p.weak, p.card_stroke);
                }
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Issue のページを開く ↗");
    if resp.hovered() {
        ui.painter()
            .rect_filled(resp.rect, 6.0, p.card_stroke.gamma_multiply(0.35));
    }
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(&item.url));
    }
}
