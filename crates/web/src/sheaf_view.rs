//! 論文ライブラリの「Sheaf」（#119）: 論文整理のまとまりに、論文グラフのツリーと系統図を紐づけて管理する。
//!
//! - 一覧: 自分の Sheaf。押すとその Sheaf の画面へ
//! - Sheaf の画面: 名前・説明、紐づけた論文グラフ・系統図（開く・外す）、紐づけられるもの
//! - 書き換えたら、応答の一覧で置き換える

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::sheaf::{
    MAX_SHEAF_NAME_CHARS, MAX_SHEAF_NOTE_CHARS, SheafEntry, SheafInfo, SheafItem, SheafKind,
    SheafPut, SheafUpdate, SheavesResponse, linkable,
};

use crate::library_view::{Action, LibraryView};
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

const ICON: &str = "\u{E466}";

#[derive(Default)]
struct State {
    list: Option<Vec<SheafInfo>>,
    busy: bool,
    error: Option<String>,
    /// 開いている Sheaf（None なら一覧）
    current: Option<i64>,
    new_name: String,
    /// 名前と説明の編集（保存するまでの文字）
    edit: Option<(String, String)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// Sheaf の数（読んでいなければ None）。
pub fn count() -> Option<usize> {
    with(|s| s.list.as_ref().map(Vec::len))
}

/// 一覧を読み直す（画面を開いたとき）。
pub fn refresh(ctx: &egui::Context) {
    send(ctx, crate::api::fetch_sheaves(), |_| {});
}

/// 要求を送り、応答の一覧で置き換える。うまくいったら `done`。
fn send(
    ctx: &egui::Context,
    request: impl std::future::Future<Output = Result<SheavesResponse, String>> + 'static,
    done: impl FnOnce(&mut State) + 'static,
) {
    if with(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = request.await;
        with(|s| {
            s.busy = false;
            match result {
                Ok(r) => {
                    s.list = Some(r.sheaves);
                    s.error = None;
                    done(s);
                }
                Err(e) => s.error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

fn update(ctx: &egui::Context, id: i64, req: SheafUpdate) {
    send(
        ctx,
        async move { crate::api::update_sheaf(id, &req).await },
        |_| {},
    );
}

pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let (list, busy, error, current) =
        with(|s| (s.list.clone(), s.busy, s.error.clone(), s.current));
    if let Some(e) = &error {
        crate::app::notice(ui, p, e);
    }
    let Some(list) = list else {
        if busy {
            ui.spinner();
        } else if theme::subtle_button(ui, "もう一度読み込む").clicked() {
            refresh(ui.ctx());
        }
        return;
    };
    match current.and_then(|c| list.iter().find(|s| s.id == c)) {
        Some(sheaf) => detail(this, ui, p, sheaf, busy, actions),
        None => index(ui, p, &list, busy),
    }
}

/// 一覧と、新しく作る欄。
fn index(ui: &mut egui::Ui, p: &Palette, list: &[SheafInfo], busy: bool) {
    let mut name = with(|s| s.new_name.clone());
    ui.horizontal_wrapped(|ui| {
        let field = ui.add(
            TextField::singleline(&mut name)
                .id_salt("sheaf_new")
                .hint_text("新しい Sheaf の名前（例: VLA の調査）")
                .char_limit(MAX_SHEAF_NAME_CHARS)
                .desired_width(280.0),
        );
        let ready = !busy && !name.trim().is_empty();
        let entered = crate::text_field::submitted(ui, &field);
        if (theme::primary_button(ui, "＋ 作る", ready).clicked() || entered) && ready {
            let req = SheafPut {
                name: name.clone(),
                note: String::new(),
            };
            send(
                ui.ctx(),
                async move { crate::api::create_sheaf(&req).await },
                |s| {
                    s.new_name.clear();
                    // 作ったもの（番号がいちばん大きい）を開いて、続けて紐づけられるようにする
                    s.current = s.list.iter().flatten().map(|x| x.id).max();
                    s.edit = None;
                },
            );
        }
        if busy {
            ui.spinner();
        }
    });
    with(|s| s.new_name = name);
    ui.add_space(8.0);
    if list.is_empty() {
        theme::empty_state(
            ui,
            ICON,
            "まだ Sheaf はありません",
            "テーマごとに Sheaf を作り、関係する論文グラフのツリーと系統図をいくつでもまとめておけます",
            None,
        );
    }
    for sheaf in list {
        let resp = theme::card_button(ui, |ui| {
            ui.label(
                RichText::new(format!("{ICON} {}", sheaf.name))
                    .size(theme::body())
                    .strong()
                    .color(p.strong),
            );
            let count = |kind| sheaf.items.iter().filter(|i| i.kind == kind).count();
            ui.label(
                RichText::new(format!(
                    "論文グラフ {}・系統図 {}・更新 {}",
                    count(SheafKind::Tree),
                    count(SheafKind::Lineage),
                    crate::app::format_time(sheaf.updated_at)
                ))
                .size(theme::caption())
                .color(p.weak),
            );
            if let Some(line) = sheaf.note.lines().next() {
                ui.label(RichText::new(line).size(theme::caption()).color(p.text));
            }
        });
        if theme::named(resp, &sheaf.name).clicked() {
            with(|s| {
                s.current = Some(sheaf.id);
                s.edit = None;
                s.error = None;
            });
        }
        ui.add_space(6.0);
    }
}

fn detail(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    sheaf: &SheafInfo,
    busy: bool,
    actions: &mut Vec<Action>,
) {
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        if theme::subtle_button(ui, "← Sheaf の一覧").clicked() {
            with(|s| {
                s.current = None;
                s.edit = None;
            });
        }
        ui.label(
            RichText::new(&sheaf.name)
                .size(theme::title())
                .strong()
                .color(p.strong),
        );
        if busy {
            ui.spinner();
        }
    });
    if !sheaf.note.is_empty() {
        ui.label(RichText::new(&sheaf.note).size(theme::body()).color(p.text));
    }
    edit_row(ui, sheaf, busy);

    let trees = this.borrow().library.trees.clone();
    let charts = crate::lineage_view::cached_list(&ctx);
    let candidates = linkable(&trees, &charts);
    for (kind, title, empty) in [
        (
            SheafKind::Tree,
            "\u{EB58} 論文グラフ",
            "まだありません。下の「紐づける」から選びます",
        ),
        (
            SheafKind::Lineage,
            "\u{E67C} 系統図",
            "まだありません。下の「紐づける」から選びます",
        ),
    ] {
        ui.add_space(12.0);
        theme::section_title(ui, title);
        ui.add_space(4.0);
        let mut any = false;
        for e in sheaf.items.iter().filter(|e| e.kind == kind) {
            any = true;
            linked_card(this, ui, p, sheaf.id, e, busy, actions);
            ui.add_space(4.0);
        }
        if !any {
            ui.label(RichText::new(empty).size(theme::caption()).color(p.weak));
        }
    }

    ui.add_space(12.0);
    theme::section_title(ui, "＋ 紐づける");
    ui.add_space(4.0);
    let rest: Vec<&SheafEntry> = candidates
        .iter()
        .filter(|c| !sheaf.items.iter().any(|i| i.item() == c.item()))
        .collect();
    if rest.is_empty() {
        ui.label(
            RichText::new(
                "紐づけられるものは全部入っています。論文グラフの画面で、ツリーや系統図を作れます",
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
    sheaf: i64,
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
            if theme::subtle_button(ui, "外す")
                .on_hover_text("この Sheaf から外します（論文グラフ・系統図は消えません）")
                .clicked()
                && !busy
            {
                update(
                    &ctx,
                    sheaf,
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

/// 名前と説明の編集・Sheaf を消す。
fn edit_row(ui: &mut egui::Ui, sheaf: &SheafInfo, busy: bool) {
    let ctx = ui.ctx().clone();
    let Some((mut name, mut note)) = with(|s| s.edit.clone()) else {
        ui.horizontal_wrapped(|ui| {
            if theme::subtle_button(ui, "\u{E3B4} 名前と説明").clicked() {
                with(|s| s.edit = Some((sheaf.name.clone(), sheaf.note.clone())));
            }
            if theme::confirm_delete_button(
                ui,
                ("sheaf_delete", sheaf.id),
                "\u{E4A6} 削除",
                "この Sheaf を削除します。紐づけた論文グラフ・系統図は残ります。",
                !busy,
            ) {
                let id = sheaf.id;
                send(
                    &ctx,
                    async move { crate::api::delete_sheaf(id).await },
                    |s| s.current = None,
                );
            }
        });
        return;
    };
    let mut keep = true;
    theme::card(ui, |ui| {
        ui.add(
            TextField::singleline(&mut name)
                .id_salt("sheaf_name")
                .hint_text("名前")
                .char_limit(MAX_SHEAF_NAME_CHARS)
                .desired_width(280.0),
        );
        ui.add(
            TextField::multiline(&mut note)
                .id_salt("sheaf_note")
                .hint_text("説明（任意）")
                .char_limit(MAX_SHEAF_NOTE_CHARS)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "保存", !busy && !name.trim().is_empty()).clicked() {
                let id = sheaf.id;
                let req = SheafUpdate {
                    name: Some(name.clone()),
                    note: Some(note.clone()),
                    ..Default::default()
                };
                send(
                    &ctx,
                    async move { crate::api::update_sheaf(id, &req).await },
                    |s| s.edit = None,
                );
            }
            if theme::subtle_button(ui, "やめる").clicked() {
                keep = false;
            }
        });
    });
    with(|s| s.edit = keep.then_some((name, note)));
}
