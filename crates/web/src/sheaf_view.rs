//! 論文ライブラリの「Sheaf」（#119）: 論文整理のまとまりに、論文と、論文グラフのツリー・系統図を紐づけて管理する。
//!
//! - 一覧: 自分の Sheaf。押すとその Sheaf の画面へ。下に、論文グラフのツリーと系統図の全部（ここが論文グラフの入口）
//! - Sheaf の画面: 名前・説明、紐づけた論文（マイライブラリと同じカード）、論文グラフ・系統図（開く・外す）、紐づけられるもの
//! - ほかの画面の論文には「Sheaf ▾」（[`paper_menu`]）を置き、入れる・外すができる
//! - 書き換えたら、応答の一覧で置き換える

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::mylib::MyLibraryItem;
use paper_reader_shared::sheaf::{
    MAX_SHEAF_NAME_CHARS, MAX_SHEAF_NOTE_CHARS, MAX_SHEAF_PAPERS_AT_ONCE, SheafEntry, SheafInfo,
    SheafItem, SheafKind, SheafPaper, SheafPut, SheafUpdate, SheavesResponse, linkable,
};

use crate::library_view::{Action, LibraryView};
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

const ICON: &str = "\u{E466}";
/// 紐づける論文を選ぶ欄に、一度に出す数
const PICKER_ROWS: usize = 30;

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
    /// 紐づける論文を選ぶ欄を開いている
    picking: bool,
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

/// 開いている Sheaf の名前（論文グラフから戻るボタンに出す）。
pub fn current_name() -> Option<String> {
    with(|s| {
        let id = s.current?;
        let list = s.list.as_ref()?;
        list.iter().find(|x| x.id == id).map(|x| x.name.clone())
    })
}

/// 論文のカードに置く「Sheaf ▾」。入っている Sheaf に印を付け、押すと入れる・外す。
pub fn paper_menu(ui: &mut egui::Ui, key: &str, title: &str, authors: &[String]) {
    let (list, busy, failed) = with(|s| (s.list.clone(), s.busy, s.error.is_some()));
    if list.is_none() && !busy && !failed {
        refresh(ui.ctx());
    }
    let list = list.unwrap_or_default();
    let inside: Vec<&str> = list
        .iter()
        .filter(|s| s.has_paper(key))
        .map(|s| s.name.as_str())
        .collect();
    let label = match inside.as_slice() {
        [] => format!("{ICON} Sheaf ▾"),
        [one] => format!("{ICON} {} ▾", shorten(one)),
        more => format!("{ICON} {} ほか {} ▾", shorten(more[0]), more.len() - 1),
    };
    let r = ui.menu_button(RichText::new(label).size(theme::body()), |ui| {
        ui.set_min_width(200.0);
        if list.is_empty() {
            ui.label("まだ Sheaf はありません。論文ライブラリの「Sheaf」で作れます");
        }
        for s in &list {
            let mut on = s.has_paper(key);
            if ui
                .add_enabled(!busy, egui::Checkbox::new(&mut on, &s.name))
                .changed()
            {
                let base = paper_reader_shared::library::arxiv_base_id(key).unwrap_or(key);
                let req = if on {
                    SheafUpdate {
                        add_papers: vec![SheafPaper {
                            key: base.to_string(),
                            title: title.to_string(),
                            authors: authors.to_vec(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }
                } else {
                    SheafUpdate {
                        remove_papers: vec![base.to_string()],
                        ..Default::default()
                    }
                };
                update(ui.ctx(), s.id, req);
            }
        }
        // 上限などで断られたら、押した場所で知らせる
        if let Some(e) = with(|s| s.error.clone()) {
            let p = theme::palette(ui.ctx());
            ui.label(RichText::new(e).color(p.error));
        }
    });
    r.response.on_hover_text(
        "この論文を Sheaf（テーマごとのまとまり）に紐づけます。いくつにでも入れられます",
    );
}

fn shorten(name: &str) -> String {
    const MAX: usize = 14;
    if name.chars().count() <= MAX {
        return name.to_string();
    }
    format!("{}…", name.chars().take(MAX).collect::<String>())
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
        None => {
            index(ui, p, &list, busy);
            all_graphs(this, ui, p, actions);
        }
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
                    s.picking = true;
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
            "テーマごとに Sheaf を作り、関係する論文と、論文グラフ・系統図をいくつでもまとめておけます",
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
                    "論文 {}・論文グラフ {}・系統図 {}・更新 {}",
                    sheaf.papers.len(),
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
                s.picking = sheaf.papers.is_empty();
            });
        }
        ui.add_space(6.0);
    }
}

/// 論文グラフのツリーと系統図の全部（Sheaf に入れていないものも、ここから開く）。
fn all_graphs(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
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

/// 紐づけた論文（マイライブラリと同じカード）と、紐づける論文を選ぶ欄。
fn papers(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, sheaf: &SheafInfo, busy: bool) {
    ui.add_space(12.0);
    let mut picking = with(|s| s.picking);
    ui.horizontal_wrapped(|ui| {
        theme::section_title(ui, &format!("\u{E46A} 論文 {}", sheaf.papers.len()));
        let label = if picking {
            "選ぶ欄を閉じる"
        } else {
            "＋ 論文を紐づける"
        };
        if theme::subtle_button(ui, label).clicked() {
            picking = !picking;
        }
    });
    with(|s| s.picking = picking);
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
            if ui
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
                s.picking = false;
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
    papers(this, ui, p, sheaf, busy);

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
            linked_card(this, ui, p, sheaf.id, e, busy, actions);
            ui.add_space(4.0);
        }
        if !any {
            ui.label(RichText::new(empty).size(theme::caption()).color(p.weak));
        }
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
                "この Sheaf を削除します。紐づけた論文・論文グラフ・系統図は残ります。",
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
