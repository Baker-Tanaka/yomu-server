//! Sheaf に紐づけたもの: 論文（マイライブラリと同じカード）と、論文グラフのツリー・系統図。

use std::cell::Cell;

use eframe::egui::{self, RichText};
use paper_reader_shared::mylib::MyLibraryItem;
use paper_reader_shared::sheaf::{
    MAX_SHEAF_PAPERS_AT_ONCE, SheafEntry, SheafInfo, SheafItem, SheafKind, SheafPaper, SheafUpdate,
    linkable,
};

use crate::library_view::{Action, LibraryView};
use crate::sheaf_view::update;
use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// 紐づける論文を選ぶ欄に、一度に出す数
const PICKER_ROWS: usize = 30;

thread_local! {
    /// 紐づける論文を選ぶ欄を開いている
    static PICKING: Cell<bool> = const { Cell::new(false) };
}

pub fn set_picking(on: bool) {
    PICKING.with(|c| c.set(on));
}

/// 紐づけた論文（マイライブラリと同じカード）と、紐づける論文を選ぶ欄。
pub fn papers(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, sheaf: &SheafInfo, busy: bool) {
    ui.add_space(12.0);
    let mut picking = sheaf.mine && PICKING.with(Cell::get);
    ui.horizontal_wrapped(|ui| {
        theme::section_title(ui, &format!("\u{E46A} 論文 {}", sheaf.papers.len()));
        let label = if picking {
            "選ぶ欄を閉じる"
        } else {
            "＋ 論文を紐づける"
        };
        if sheaf.mine && theme::subtle_button(ui, label).clicked() {
            picking = !picking;
        }
    });
    set_picking(picking);
    ui.add_space(4.0);
    if picking {
        theme::card(ui, |ui| picker(ui, p, sheaf, busy));
        ui.add_space(8.0);
    }
    if sheaf.papers.is_empty() {
        ui.label(
            RichText::new("まだありません。上の欄か、論文のカードの「Sheaf ▾」で紐づけます")
                .size(theme::caption())
                .color(p.weak),
        );
        return;
    }
    let query = crate::list_search::field(ui, p, "sheaf_papers", "題名・著者・タグ・メモで探す");
    let items: Vec<MyLibraryItem> = sheaf.papers.iter().map(as_item).collect();
    let shown: Vec<&MyLibraryItem> = items
        .iter()
        .filter(|i| crate::mylib_view::matches_item(i, &query))
        .collect();
    crate::list_search::count_label(ui, p, shown.len(), items.len());
    for item in shown {
        crate::mylib_view::paper_card(this, ui, p, item, "紐づけ", |ui| {
            if sheaf.mine
                && ui
                    .add_enabled(!busy, egui::Button::new("この Sheaf から外す"))
                    .on_hover_text("論文そのもの・タグ・メモは消えません")
                    .clicked()
            {
                let req = SheafUpdate {
                    remove_papers: vec![item.paper_id.clone()],
                    ..Default::default()
                };
                update(ui.ctx(), sheaf.id, req);
                ui.close();
            }
            // ネット記事は URL が要るので、マイライブラリの登録欄から入れる
            if item.url.is_empty() {
                crate::mylib_view::mine_button(ui, p, &item.paper_id, &item.title, &item.authors);
            }
        });
        ui.add_space(6.0);
    }
}

fn as_item(p: &SheafPaper) -> MyLibraryItem {
    MyLibraryItem {
        paper_id: p.key.clone(),
        title: p.title.clone(),
        authors: p.authors.clone(),
        added_at: p.added_at,
        url: p.url.clone(),
    }
}

/// マイライブラリから、紐づける論文を選ぶ。
fn picker(ui: &mut egui::Ui, p: &Palette, sheaf: &SheafInfo, busy: bool) {
    let ctx = ui.ctx().clone();
    ui.label(
        RichText::new("マイライブラリから選びます。タグの名前でも絞れます")
            .size(theme::caption())
            .color(p.weak),
    );
    let query = crate::list_search::field(ui, p, "sheaf_pick", "題名・著者・タグ・メモで探す");
    let Some(found) = crate::mylib_view::search(&ctx, &query) else {
        ui.spinner();
        return;
    };
    let rest: Vec<MyLibraryItem> = found
        .into_iter()
        .filter(|i| !sheaf.has_paper(&i.paper_id))
        .collect();
    let add = |items: &[MyLibraryItem]| SheafUpdate {
        add_papers: items
            .iter()
            .map(|i| SheafPaper {
                key: i.paper_id.clone(),
                title: i.title.clone(),
                authors: i.authors.clone(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    if rest.is_empty() {
        ui.label(
            RichText::new("紐づけられる論文はありません（入っているか、条件に合いません）")
                .size(theme::caption())
                .color(p.weak),
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("{} 件", rest.len()))
                .size(theme::caption())
                .color(p.weak),
        );
        // 絞り込んだときだけ（うっかり全部を入れないように）
        if !query.trim().is_empty()
            && rest.len() > 1
            && rest.len() <= MAX_SHEAF_PAPERS_AT_ONCE
            && theme::subtle_button(ui, &format!("＋ この {} 件を全部入れる", rest.len())).clicked()
            && !busy
        {
            update(&ctx, sheaf.id, add(&rest));
        }
    });
    for item in rest.iter().take(PICKER_ROWS) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled_ui(!busy, |ui| {
                    theme::named(
                        theme::subtle_button(ui, "＋"),
                        &format!("{} を紐づける", item.title),
                    )
                })
                .inner
                .clicked()
            {
                update(&ctx, sheaf.id, add(std::slice::from_ref(item)));
            }
            ui.add(egui::Label::new(RichText::new(&item.title).color(p.text)).wrap());
        });
    }
    if rest.len() > PICKER_ROWS {
        ui.label(
            RichText::new(format!(
                "ほかに {} 件あります。文字で絞ってください",
                rest.len() - PICKER_ROWS
            ))
            .size(theme::caption())
            .color(p.weak),
        );
    }
}

/// 論文グラフのツリーと系統図の全部（Sheaf に入れていないものも、ここから開く）。
pub fn all_graphs(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    ui.add_space(16.0);
    theme::section_title(ui, "\u{EB58} 論文グラフと系統図");
    ui.label(
        RichText::new("どの Sheaf にも入れていないものも、ここから開けます。新しいツリー・系統図は、開いた先の画面で作れます")
            .size(theme::caption())
            .color(p.weak),
    );
    ui.add_space(4.0);
    let trees = this.borrow().library.trees.clone();
    let charts = crate::lineage_view::cached_list(&ctx);
    ui.horizontal_wrapped(|ui| {
        for e in linkable(&trees, &charts) {
            if theme::subtle_button(ui, &entry_label(&e)).clicked() {
                open_item(this, &ctx, e.item());
                actions.push(Action::SetView(LibraryView::Graph));
            }
        }
    });
}

/// 紐づけた論文グラフ・系統図と、紐づけられるもの。
pub fn graphs(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    sheaf: &SheafInfo,
    busy: bool,
    actions: &mut Vec<Action>,
) {
    let ctx = ui.ctx().clone();
    let trees = this.borrow().library.trees.clone();
    let charts = crate::lineage_view::cached_list(&ctx);
    let candidates = linkable(&trees, &charts);
    for (kind, title, empty) in [
        (
            SheafKind::Tree,
            "\u{EB58} 論文グラフ",
            "まだありません。下の「論文グラフ・系統図を紐づける」から選びます",
        ),
        (
            SheafKind::Lineage,
            "\u{E67C} 系統図",
            "まだありません。下の「論文グラフ・系統図を紐づける」から選びます",
        ),
    ] {
        ui.add_space(12.0);
        theme::section_title(ui, title);
        ui.add_space(4.0);
        let mut any = false;
        for e in sheaf.items.iter().filter(|e| e.kind == kind) {
            any = true;
            linked_card(this, ui, p, sheaf, e, busy, actions);
            ui.add_space(4.0);
        }
        if !any {
            // 共有された人は紐づけられない（系統図は、共有されたものだけが見える）
            let empty = if sheaf.mine {
                empty
            } else {
                "共有されているものはありません"
            };
            ui.label(RichText::new(empty).size(theme::caption()).color(p.weak));
        }
    }

    if !sheaf.mine {
        return;
    }
    ui.add_space(12.0);
    theme::section_title(ui, "＋ 論文グラフ・系統図を紐づける");
    ui.add_space(4.0);
    let rest: Vec<&SheafEntry> = candidates
        .iter()
        .filter(|c| !sheaf.items.iter().any(|i| i.item() == c.item()))
        .collect();
    if rest.is_empty() {
        ui.label(
            RichText::new(
                "紐づけられるものは全部入っています。Sheaf の一覧の「論文グラフと系統図」から開いた画面で、ツリーや系統図を作れます",
            )
            .size(theme::caption())
            .color(p.weak),
        );
    }
    ui.horizontal_wrapped(|ui| {
        for e in rest {
            if theme::subtle_button(ui, &format!("＋ {}", entry_label(e)))
                .on_hover_text("この Sheaf に紐づけます（ほかの Sheaf にも入れられます）")
                .clicked()
                && !busy
            {
                update(
                    &ctx,
                    sheaf.id,
                    SheafUpdate {
                        add: vec![e.item()],
                        ..Default::default()
                    },
                );
            }
        }
    });
}

fn entry_label(e: &SheafEntry) -> String {
    let icon = match e.kind {
        SheafKind::Tree => "\u{EB58}",
        SheafKind::Lineage => "\u{E67C}",
    };
    let label = format!("{icon} {}（{} 本）", e.title, e.papers);
    if e.mine {
        label
    } else {
        format!("{label}・{} さん", e.owner)
    }
}

/// 紐づけたもの 1 件（開く・外す）。
fn linked_card(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    sheaf: &SheafInfo,
    e: &SheafEntry,
    busy: bool,
    actions: &mut Vec<Action>,
) {
    let ctx = ui.ctx().clone();
    theme::card(ui, |ui| {
        ui.label(
            RichText::new(entry_label(e))
                .size(theme::body())
                .color(p.strong),
        );
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "開く", true).clicked() {
                open_item(this, &ctx, e.item());
                actions.push(Action::SetView(LibraryView::Graph));
            }
            if sheaf.mine
                && theme::subtle_button(ui, "外す")
                    .on_hover_text("この Sheaf から外します（論文グラフ・系統図は消えません）")
                    .clicked()
                && !busy
            {
                update(
                    &ctx,
                    sheaf.id,
                    SheafUpdate {
                        remove: vec![e.item()],
                        ..Default::default()
                    },
                );
            }
        });
    });
}

fn open_item(this: &SharedRef, ctx: &egui::Context, item: SheafItem) {
    match item.kind {
        SheafKind::Tree => {
            crate::lineage_view::set_active(false);
            crate::tree_bar::select(this, ctx, item.id);
        }
        SheafKind::Lineage => crate::lineage_view::open_chart(ctx, item.id),
    }
}
