//! 論文ライブラリの「Sheaf」（#119）: 論文整理のまとまりに、論文と、論文グラフのツリー・系統図を紐づけて管理する。
//!
//! - 一覧: 自分の Sheaf。押すとその Sheaf の画面へ。下に、論文グラフのツリーと系統図の全部（ここが論文グラフの入口）
//! - Sheaf の画面: AI の下書きの知らせと、まとめ・比較表・論文・グラフ・履歴のタブ（それぞれ別のファイル。中身は [`crate::sheaf_detail`]）
//! - ほかの画面の論文には「Sheaf ▾」（[`paper_menu`]）を置き、入れる・外すができる
//! - 書き換えたら、応答の一覧で置き換える

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::sheaf::{
    MAX_SHEAF_NAME_CHARS, MAX_SHEAF_NOTE_CHARS, SheafDetail, SheafInfo, SheafKind, SheafPaper,
    SheafPut, SheafUpdate, SheavesResponse,
};

use crate::library_view::{Action, LibraryView};
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

const ICON: &str = "\u{E466}";

/// Sheaf の画面のタブ。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Summary,
    Chat,
    Table,
    Papers,
    Graphs,
    History,
}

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
    tab: Tab,
    /// 下書きの画面を開いている
    drafting: bool,
    /// 通信中に、もう一度読むように頼まれた
    again: bool,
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
    if with(|s| s.busy) {
        with(|s| s.again = true);
        return;
    }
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
                    crate::sheaf_chat_view::mark_stale();
                    s.error = None;
                    done(s);
                }
                Err(e) => s.error = Some(e),
            }
        });
        if with(|s| std::mem::take(&mut s.again)) {
            refresh(&ctx);
        }
        ctx.request_repaint();
    });
}

pub fn update(ctx: &egui::Context, id: i64, req: SheafUpdate) {
    send(
        ctx,
        async move { crate::api::update_sheaf(id, &req).await },
        |_| {},
    );
}

/// この Sheaf の画面を見ているか（作業台・下書きが見えている）。
pub fn is_showing(this: &SharedRef, id: i64) -> bool {
    id != 0 && at_sheaves(this) && with(|s| s.current == Some(id))
}

/// 外の AI が始めるのを待つ画面か（AI に任せた Sheaf を開いている）。
pub fn waiting_for_ai(this: &SharedRef) -> bool {
    at_sheaves(this)
        && with(|s| {
            let list = s.list.iter().flatten();
            s.current
                .is_some_and(|id| list.clone().any(|x| x.id == id && x.ai))
        })
}

fn at_sheaves(this: &SharedRef) -> bool {
    let s = this.borrow();
    s.library.open && s.library.view == LibraryView::Sheaves
}

/// 「まとめ」のタブに移る。
pub fn show_summary() {
    with(|s| s.tab = Tab::Summary);
}

/// AI が書いた・反映したあとに、一覧と開いている Sheaf を読み直す。
pub fn mark_changed(ctx: &egui::Context) {
    crate::sheaf_detail::mark_stale();
    refresh(ctx);
}

/// 下書きの画面を閉じて、作業台を見せる。
pub fn show_stage() {
    with(|s| s.drafting = false);
}

/// Sheaf の画面を開く（下書きがあれば、下書きから）。0 なら一覧のまま。
pub fn open(id: i64) {
    if id > 0 {
        with(|s| {
            s.current = Some(id);
            s.drafting = true;
            s.edit = None;
        });
        crate::sheaf_detail::mark_stale();
    }
}

/// 比較表か、AI の作業台を開いている（画面の幅を広く使う）。
pub fn wants_width() -> bool {
    with(|s| {
        s.current.is_some_and(|id| {
            s.tab == Tab::Table || (!s.drafting && crate::agent_runs::stage_open(id))
        })
    })
}

/// 開いている Sheaf の名前（論文グラフから戻るボタンに出す）。
pub fn current_name() -> Option<String> {
    with(|s| {
        let id = s.current?;
        let list = s.list.as_ref()?;
        list.iter().find(|x| x.id == id).map(|x| x.name.clone())
    })
}

/// どれかの Sheaf に入っているか（読んでいなければ false）。
pub fn contains(key: &str) -> bool {
    with(|s| s.list.iter().flatten().any(|x| x.has_paper(key)))
}

/// 自分の Sheaf の番号と名前（まだなら読みに行く）。
pub fn mine(ctx: &egui::Context) -> Vec<(i64, String)> {
    let (list, busy, failed) = with(|s| (s.list.clone(), s.busy, s.error.is_some()));
    if list.is_none() && !busy && !failed {
        refresh(ctx);
    }
    let mine = list.into_iter().flatten().filter(|s| s.mine);
    mine.map(|s| (s.id, s.name)).collect()
}

/// 論文のカードに置く「Sheaf ▾」。入っている Sheaf に印を付け、押すと入れる・外す。
pub fn paper_menu(ui: &mut egui::Ui, key: &str, title: &str, authors: &[String]) {
    let (list, busy, failed) = with(|s| (s.list.clone(), s.busy, s.error.is_some()));
    if list.is_none() && !busy && !failed {
        refresh(ui.ctx());
    }
    let list: Vec<SheafInfo> = list
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.mine)
        .collect();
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
            index(ui, p, &list, busy, actions);
            crate::sheaf_links_view::all_graphs(this, ui, p, actions);
            old_records(ui, p, actions);
        }
    }
}

/// 一覧と、新しく作る欄。
fn index(
    ui: &mut egui::Ui,
    p: &Palette,
    list: &[SheafInfo],
    busy: bool,
    actions: &mut Vec<Action>,
) {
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
                    s.tab = Tab::Summary;
                    crate::sheaf_links_view::set_picking(true);
                },
            );
        }
        if theme::subtle_button(ui, "すべての文書に聞く")
            .on_hover_text("Sheaf を選ばずに、持っている論文と PDF の全体に質問します")
            .clicked()
        {
            actions.push(Action::SetView(LibraryView::Ask));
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
            "テーマごとに Sheaf を作り、知りたいこと・結論・比較表・論文・グラフを 1 つにまとめます。調べるのは AI に任せられます",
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
            if !sheaf.mine {
                caption(
                    ui,
                    &format!("\u{E4D6} {} さんが共有（読むだけ）", sheaf.owner),
                    p.weak,
                );
            }
            if let Some(d) = sheaf.draft {
                caption(ui, &format!("\u{E6A2} {}", d.label()), p.accent);
            }
            if let Some(line) = sheaf.note.lines().next() {
                ui.label(RichText::new(line).size(theme::caption()).color(p.text));
            }
        });
        if theme::named(resp, &sheaf.name).clicked() {
            with(|s| {
                s.current = Some(sheaf.id);
                s.edit = None;
                s.error = None;
                s.tab = Tab::Summary;
                s.drafting = false;
                crate::sheaf_links_view::set_picking(sheaf.papers.is_empty());
            });
        }
        ui.add_space(6.0);
    }
}

fn caption(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.label(RichText::new(text).size(theme::caption()).color(color));
}

/// Sheaf ができる前の、調査の記録への入口（あるときだけ）。
fn old_records(ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let n = crate::research_view::old_count(ui.ctx());
    if n == 0 {
        return;
    }
    ui.add_space(16.0);
    theme::section_title(ui, "\u{E198} 過去の調査の記録");
    caption(
        ui,
        "Sheaf に結びついていない、前の版の取り込みの記録です",
        p.weak,
    );
    if theme::subtle_button(ui, &format!("開く（{n} 件）")).clicked() {
        actions.push(Action::SetView(LibraryView::Research));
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
    let snap = crate::sheaf_detail::get(&ctx, sheaf.id);
    let busy = busy || snap.busy;
    let name = RichText::new(&sheaf.name)
        .size(theme::title())
        .strong()
        .color(p.strong);
    // 狭い画面では、長い名前がボタンの下へ回り込まないように、次の行に置く
    let narrow = theme::is_mobile();
    ui.horizontal_wrapped(|ui| {
        if theme::subtle_button(ui, "← Sheaf の一覧").clicked() {
            with(|s| {
                s.current = None;
                s.edit = None;
                s.drafting = false;
            });
            crate::sheaf_detail::set_notice(None);
        }
        if !narrow {
            ui.label(name.clone());
        }
        if !sheaf.mine {
            let who = format!("\u{E4D6} {} さんの Sheaf（読むだけ）", sheaf.owner);
            theme::chip(ui, &who, p.accent, p.accent_soft);
        }
        if busy {
            ui.spinner();
        }
    });
    if narrow {
        ui.add(egui::Label::new(name).wrap());
        ui.add_space(4.0);
    }
    if let Some(e) = &snap.error {
        crate::app::notice(ui, p, e);
        if theme::subtle_button(ui, "読み直す").clicked() {
            crate::sheaf_detail::mark_stale();
        }
    }
    if let Some(n) = &snap.notice {
        ui.label(RichText::new(n).color(p.ok));
    }
    let Some(d) = snap.data else {
        return;
    };
    let drafting = with(|s| s.drafting) && d.draft.is_some();
    let mut stage = crate::stage_view::Shown::default();
    if sheaf.mine {
        crate::agent_runs::watch(&ctx, sheaf.id);
        // 下書きを確かめているあいだは、下書きだけを見せる
        if !drafting {
            stage = crate::stage_view::show(ui, p, sheaf, d.draft.as_ref());
        }
    }
    if let Some(draft) = &d.draft {
        if with(|s| s.drafting) {
            if crate::sheaf_draft_view::page(this, ui, p, sheaf, &d, draft, busy) {
                with(|s| s.drafting = false);
            }
            return;
        }
        if stage.review || (!stage.visible && crate::sheaf_draft_view::banner(ui, p, draft)) {
            with(|s| s.drafting = true);
        }
        ui.add_space(8.0);
    } else {
        with(|s| s.drafting = false);
    }
    if !sheaf.note.is_empty() {
        ui.label(RichText::new(&sheaf.note).size(theme::body()).color(p.text));
    }
    let mut tab = with(|s| s.tab);
    let mut tabs = vec![
        (Tab::Summary, "まとめ"),
        (Tab::Chat, "質問"),
        (Tab::Table, "比較表"),
        (Tab::Papers, "論文"),
        (Tab::Graphs, "グラフ"),
    ];
    if sheaf.mine {
        tabs.push((Tab::History, "履歴"));
    } else if tab == Tab::History {
        tab = Tab::Summary;
    }
    if theme::segmented(ui, &mut tab, &tabs) {
        crate::sheaf_detail::set_notice(None);
    }
    with(|s| s.tab = tab);
    ui.add_space(8.0);
    match tab {
        Tab::Summary => {
            crate::sheaf_summary_view::page(this, ui, p, sheaf, &d, busy);
            if sheaf.mine {
                ui.add_space(12.0);
                edit_row(ui, sheaf, busy);
            }
        }
        Tab::Chat => crate::sheaf_chat_view::page(this, ui, p, sheaf, &d),
        Tab::Table => crate::sheaf_table_view::page(this, ui, p, sheaf, &d, busy),
        Tab::Papers => crate::sheaf_links_view::papers(this, ui, p, sheaf, busy),
        Tab::Graphs => crate::sheaf_links_view::graphs(this, ui, p, sheaf, busy, actions),
        Tab::History => history(this, ui, p, sheaf, &d, busy),
    }
}

/// 反映の履歴（1 回分ずつ、理由を見る・元に戻す・その時点の報告をコピーする）。
fn history(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    sheaf: &SheafInfo,
    d: &SheafDetail,
    busy: bool,
) {
    crate::research_view::message(ui, p);
    if d.history.is_empty() {
        ui.label(
            RichText::new("AI の下書きを反映すると、何を採り、何を見送ったかが理由つきで残ります。1 回分ずつ元に戻せます")
                .size(theme::caption())
                .color(p.weak),
        );
    }
    for h in &d.history {
        theme::card(ui, |ui| {
            crate::research_view::sheet(this, ui, p, h, busy);
            if let Some(after) = h.after.as_ref().filter(|_| h.undone_at == 0)
                && theme::subtle_button(ui, "この時点の報告をコピー")
                    .on_hover_text("反映した直後の問い・結論・比較表で作ります")
                    .clicked()
            {
                ui.ctx().copy_text(crate::sheaf_summary_view::report_of(
                    sheaf,
                    h.created_at,
                    after,
                    d,
                ));
            }
        });
        ui.add_space(6.0);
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
