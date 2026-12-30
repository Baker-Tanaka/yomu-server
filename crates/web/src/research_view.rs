//! 調査の記録（論文ライブラリの「調査の記録」）: AI エージェントへの依頼ごとに、採った論文と見送った論文を理由つきで見る。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use paper_reader_shared::agent::{Decision, Research, research_markdown};

use crate::state::SharedRef;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    items: Option<Vec<Research>>,
    loading: bool,
    message: Option<(bool, String)>,
    cache: CommonMarkCache,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn mark_stale() {
    with(|s| s.items = None);
}

/// Sheaf に結びついていない記録の数（まだなら読みに行き、0 を返す）。
pub fn old_count(ctx: &egui::Context) -> usize {
    if with(|s| s.items.is_none() && !s.loading) {
        run(ctx, None);
    }
    with(|s| {
        let items = s.items.iter().flatten();
        items.filter(|r| r.sheaf_id == 0).count()
    })
}

/// 元に戻した結果などの知らせ（Sheaf の履歴でも出す）。
pub fn message(ui: &mut egui::Ui, p: &Palette) {
    if let Some((ok, m)) = with(|s| s.message.clone()) {
        ui.label(RichText::new(m).color(if ok { p.ok } else { p.error }));
    }
}

enum Act {
    Undo(i64),
    Delete(i64),
}

/// 操作して（あれば）読み直す。
fn run(ctx: &egui::Context, act: Option<Act>) {
    with(|s| s.loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let message = match act {
            None => None,
            Some(Act::Undo(id)) => Some(match crate::api::undo_research(id).await {
                Ok(u) => (
                    true,
                    format!(
                        "元に戻しました。{} 件をマイライブラリから外し、前からあったものと、あとで手を入れたもの {} 件は残しました",
                        u.removed, u.kept
                    ),
                ),
                Err(e) => (false, e),
            }),
            Some(Act::Delete(id)) => crate::api::delete_research(id)
                .await
                .err()
                .map(|e| (false, e)),
        };
        let changed = message.is_some();
        if changed {
            // ほかの一覧も変わっている。ここの一覧は、このあと読んだもので置き換える
            crate::sheaf_detail::set_notice(None);
            crate::webmcp::refresh_views(&ctx);
        }
        let r = crate::api::fetch_researches().await;
        with(|s| {
            s.loading = false;
            if changed {
                s.message = message;
            }
            match r {
                Ok(r) => s.items = Some(r.items),
                Err(e) => {
                    s.items.get_or_insert_with(Vec::new);
                    s.message = Some((false, e));
                }
            }
        });
        ctx.request_repaint();
    });
}

pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    if theme::subtle_button(ui, "← Sheaf").clicked() {
        crate::library_view::set_view(this, &ctx, crate::library_view::LibraryView::Sheaves);
    }
    let (items, loading) = with(|s| (s.items.clone(), s.loading));
    if items.is_none() && !loading {
        run(&ctx, None);
    }
    message(ui, p);
    let Some(items) = items else {
        ui.spinner();
        return;
    };
    // Sheaf に反映したものは、Sheaf の「履歴」にある
    let items: Vec<Research> = items.into_iter().filter(|r| r.sheaf_id == 0).collect();
    if items.is_empty() {
        theme::empty_state(
            ui,
            "\u{E6A2}",
            "Sheaf に結びついていない記録はありません",
            "AI に頼んだ調査は、Sheaf の「履歴」に残ります",
            None,
        );
        return;
    }
    let query = crate::list_search::field(ui, p, "research", "調べもの・題名・理由で探す");
    let shown: Vec<&Research> = items.iter().filter(|r| matches(r, &query)).collect();
    crate::list_search::count_label(ui, p, shown.len(), items.len());
    for r in shown {
        ui.add_space(8.0);
        theme::card(ui, |ui| sheet(this, ui, p, r, loading));
    }
}

fn matches(r: &Research, query: &str) -> bool {
    let words: Vec<&str> = r
        .items
        .iter()
        .flat_map(|i| [i.title.as_str(), i.reason.as_str(), i.ai_reason.as_str()])
        .collect();
    let all = words.join(" ");
    paper_reader_shared::listing::matches_query(&[&r.purpose, &r.ai, &r.summary, &all], query)
}

/// 調査 1 つ分の 1 枚。
pub fn sheet(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, r: &Research, loading: bool) {
    let caption = |ui: &mut egui::Ui, t: &str| {
        ui.label(RichText::new(t).size(theme::caption()).color(p.weak));
    };
    ui.label(
        RichText::new(&r.purpose)
            .size(theme::title())
            .strong()
            .color(p.strong),
    );
    ui.horizontal_wrapped(|ui| {
        theme::chip(
            ui,
            &format!("\u{E6A2} {}", r.ai),
            p.ok,
            p.ok.gamma_multiply(0.12),
        );
        caption(ui, &crate::app::format_time(r.created_at));
        for d in Decision::ALL {
            let n = r.items.iter().filter(|i| i.decision == d).count();
            if n > 0 {
                caption(ui, &format!("{} {n} 件", d.label()));
            }
        }
        if r.undone_at > 0 {
            theme::chip(ui, "元に戻しました", p.weak, p.accent_soft);
        }
    });
    if !r.summary.is_empty() {
        ui.push_id(("research", r.id), |ui| {
            with(|s| CommonMarkViewer::new().show(ui, &mut s.cache, &r.summary));
        });
        // エージェントが書いた文なので、リンクは http・https だけを開く
        ui.ctx().output_mut(|o| {
            o.commands.retain(|c| match c {
                egui::OutputCommand::OpenUrl(u) => paper_reader_shared::note::is_safe_link(&u.url),
                _ => true,
            });
        });
    }
    egui::CollapsingHeader::new("候補の論文と理由")
        .id_salt(("research_items", r.id))
        .show(ui, |ui| {
            for i in &r.items {
                ui.horizontal_wrapped(|ui| {
                    let (fg, bg) = match i.decision {
                        Decision::Adopted => (p.ok, p.ok.gamma_multiply(0.12)),
                        _ => (p.weak, p.accent_soft),
                    };
                    theme::chip(ui, i.decision.label(), fg, bg);
                    if !i.key.is_empty() && theme::subtle_button(ui, "読む").clicked() {
                        crate::library_view::close(this, ui.ctx());
                        crate::state::open_by_id(this, ui.ctx(), &i.key);
                    }
                    ui.label(RichText::new(&i.title).color(p.text));
                });
                let reason = i.reason_text();
                if !reason.is_empty() {
                    caption(ui, &reason);
                }
            }
        });
    ui.horizontal_wrapped(|ui| {
        if theme::subtle_button(ui, "Markdown でコピー")
            .on_hover_text("報告書や特許調査の証跡に貼れる形にします")
            .clicked()
        {
            ui.ctx()
                .copy_text(research_markdown(r, crate::app::format_time));
        }
        if let Some((id, title)) = &r.lineage
            && theme::subtle_button(ui, &format!("\u{E67C} {title}")).clicked()
        {
            crate::lineage_view::open_chart(ui.ctx(), *id);
            crate::library_view::set_view(this, ui.ctx(), crate::library_view::LibraryView::Graph);
        }
        // Sheaf への反映は、結論や表だけでも戻せる
        let adopted = r.sheaf_id > 0
            || r.items.iter().any(|i| i.decision == Decision::Adopted)
            || r.lineage.is_some();
        if r.undone_at == 0
            && adopted
            && theme::confirm_button(
                ui,
                ("research_undo", r.id),
                "取り込みを元に戻す",
                "本当に元に戻す",
                "この回で変わった結論・表と、増えた論文・タグ・メモ・系統図・論文グラフを元に戻します。前からあったものと、あとで手を入れたものは残します。",
                !loading,
            )
        {
            run(ui.ctx(), Some(Act::Undo(r.id)));
        }
        if theme::confirm_delete_button(
            ui,
            ("research_delete", r.id),
            "記録を削除",
            "この調査の記録だけを削除します。取り込んだ論文は残ります。",
            !loading,
        ) {
            run(ui.ctx(), Some(Act::Delete(r.id)));
        }
    });
}
