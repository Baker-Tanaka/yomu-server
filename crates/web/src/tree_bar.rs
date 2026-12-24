//! 論文グラフのツリーの選択（#100）。グラフの上に「📁 ツリー」を出し、プロジェクトのように分けて整理する。
//!
//! - 選ぶ: 自分のツリー（「マイツリー」と作ったもの）と、メンバーが共有してくれたツリー（読むだけ）
//! - 自分のツリーは、作る・名前を変える・共有する（全員か、選んだグループ）・消す（中の論文は「マイツリー」へ移る）
//! - 論文とその下の論文を別のツリーへ移すのは、論文のカードの「📁 ツリーへ移す」

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::library::{
    DEFAULT_TREE_ID, MAX_TREE_NAME_CHARS, TreeInfo, TreeUpdate, TreesResponse,
};

use crate::library_view;
use crate::state::SharedRef;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    new_name: String,
    creating: bool,
    rename: Option<String>,
    share_open: bool,
    share_only_groups: bool,
    share_ids: Vec<i64>,
    message: Option<(bool, String)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 見ているツリーを切り替える（論文は読み直す）。
pub fn select(this: &SharedRef, ctx: &egui::Context, id: i64) {
    {
        let mut s = this.borrow_mut();
        let l = &mut s.library;
        if l.tree_id == id {
            return;
        }
        l.tree_id = id;
        l.nodes.clear();
        l.suggestions.clear();
        l.focus = None;
        l.graph.reset();
    }
    with(|s| {
        s.rename = None;
        s.share_open = false;
        s.message = None;
    });
    library_view::refresh(this, ctx);
}

/// 結果（ツリーの一覧）を反映して、グラフを読み直す。
fn apply(
    this: &SharedRef,
    ctx: &egui::Context,
    r: Result<TreesResponse, String>,
    select_name: Option<String>,
) {
    match r {
        Ok(t) => {
            let pick = select_name
                .and_then(|n| t.trees.iter().find(|x| x.mine && x.name == n).map(|x| x.id));
            {
                let mut s = this.borrow_mut();
                s.library.trees = t.trees;
                s.library.trees_loaded = true;
            }
            with(|s| s.message = None);
            match pick {
                Some(id) => select(this, ctx, id),
                None => library_view::refresh(this, ctx),
            }
        }
        Err(e) => with(|s| s.message = Some((false, e))),
    }
    ctx.request_repaint();
}

fn send(
    this: &SharedRef,
    ctx: &egui::Context,
    select_name: Option<String>,
    fut: impl std::future::Future<Output = Result<TreesResponse, String>> + 'static,
) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = fut.await;
        apply(&this, &ctx, r, select_name);
    });
}

/// グラフの上の「📁 ツリー」の行。
pub fn bar(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    crate::members_view::ensure_groups(&ctx);
    let (trees, current, read_only, owner) = {
        let s = this.borrow();
        let l = &s.library;
        (
            l.trees.clone(),
            l.tree_id,
            l.read_only,
            l.tree_owner.clone(),
        )
    };
    let cur = trees.iter().find(|t| t.id == current).cloned();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("\u{E24A} ツリー").size(crate::theme::caption()).strong().color(p.strong));
        let shown = cur
            .as_ref()
            .map_or("マイツリー".to_string(), label_of);
        egui::ComboBox::from_id_salt("tree_select")
            .selected_text(shown)
            .width(220.0)
            .show_ui(ui, |ui| {
                for t in &trees {
                    if ui.selectable_label(t.id == current, label_of(t)).clicked() {
                        select(this, &ctx, t.id);
                    }
                }
            });
        if theme::subtle_button(ui, "＋ 新しいツリー").clicked() {
            with(|s| s.creating = !s.creating);
        }
        if let Some(t) = cur.as_ref().filter(|t| t.mine && t.id != DEFAULT_TREE_ID) {
            if theme::subtle_button(ui, "\u{E3B4} 名前").clicked() {
                with(|s| s.rename = Some(t.name.clone()));
            }
            let label = if t.shared { "\u{E4D6} 共有中" } else { "\u{E4D6} 共有" };
            if theme::subtle_button(ui, label).clicked() {
                with(|s| {
                    s.share_open = !s.share_open;
                    s.share_only_groups = !t.groups.is_empty();
                    s.share_ids = t.groups.clone();
                });
            }
            if theme::confirm_delete_button(
                ui,
                ("tree_delete", t.id),
                "\u{E4A6} 削除",
                "このツリーを削除します。中の論文は「マイツリー」に移ります（論文は消えません）。共有も終わります。",
                true,
            ) {
                let id = t.id;
                send(this, &ctx, None, async move { crate::api::delete_tree(id).await });
                select(this, &ctx, DEFAULT_TREE_ID);
            }
        }
        if read_only {
            theme::chip(ui, &format!("\u{E4D6} {owner} さんのツリー（読むだけ）"), p.accent, p.accent_soft);
        }
    });
    creating(this, ui, p, &ctx);
    rename(this, ui, &ctx, cur.as_ref());
    sharing(this, ui, p, &ctx, cur.as_ref());
    if let Some((ok, m)) = with(|s| s.message.clone()) {
        ui.label(RichText::new(m).size(crate::theme::caption()).color(if ok {
            p.ok
        } else {
            p.error
        }));
    }
}

fn label_of(t: &TreeInfo) -> String {
    if t.mine {
        let mark = if t.shared { " \u{E4D6}" } else { "" };
        format!("{}（{}）{mark}", t.name, t.count)
    } else {
        format!("\u{E4D6} {}（{} さん・{}）", t.name, t.owner, t.count)
    }
}

fn creating(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    if !with(|s| s.creating) {
        return;
    }
    let mut name = with(|s| s.new_name.clone());
    ui.horizontal_wrapped(|ui| {
        theme::add_text_edit(
            ui,
            crate::text_field::TextField::singleline(&mut name)
                .hint_text("ツリーの名前（例: 3D プリンターの調査）")
                .char_limit(MAX_TREE_NAME_CHARS)
                .desired_width(260.0),
        );
        if theme::primary_button(ui, "作る", !name.trim().is_empty()).clicked() {
            let n = name.trim().to_string();
            name.clear();
            with(|s| s.creating = false);
            let n2 = n.clone();
            send(this, ctx, Some(n), async move {
                crate::api::create_tree(&n2).await
            });
        }
        if theme::subtle_button(ui, "やめる").clicked() {
            with(|s| s.creating = false);
        }
    });
    with(|s| s.new_name = name);
    let _ = p;
}

fn rename(this: &SharedRef, ui: &mut egui::Ui, ctx: &egui::Context, cur: Option<&TreeInfo>) {
    let (Some(t), Some(mut text)) = (cur, with(|s| s.rename.clone())) else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        theme::add_text_edit(
            ui,
            crate::text_field::TextField::singleline(&mut text)
                .char_limit(MAX_TREE_NAME_CHARS)
                .desired_width(260.0),
        );
        if theme::primary_button(ui, "保存", !text.trim().is_empty()).clicked() {
            let (id, n) = (t.id, text.trim().to_string());
            with(|s| s.rename = None);
            send(this, ctx, None, async move {
                crate::api::update_tree(
                    id,
                    &TreeUpdate {
                        name: Some(n),
                        ..Default::default()
                    },
                )
                .await
            });
        } else if theme::subtle_button(ui, "やめる").clicked() {
            with(|s| s.rename = None);
        } else {
            with(|s| s.rename = Some(text));
        }
    });
}

fn sharing(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
    cur: Option<&TreeInfo>,
) {
    let Some(t) = cur.filter(|t| t.mine && t.id != DEFAULT_TREE_ID) else {
        return;
    };
    if !with(|s| s.share_open) {
        return;
    }
    theme::card(ui, |ui| {
        ui.label(
            RichText::new(
                "このツリーをメンバーに共有します（読むだけ。論文は自分のものとして残ります）",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
        let (mut only, mut ids) = with(|s| (s.share_only_groups, s.share_ids.clone()));
        crate::members_view::scope_picker(ui, p, ("tree_scope", t.id), &mut only, &mut ids);
        with(|s| {
            s.share_only_groups = only;
            s.share_ids = ids.clone();
        });
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(
                ui,
                if t.shared {
                    "範囲を更新"
                } else {
                    "共有する"
                },
                true,
            )
            .clicked()
            {
                let (id, groups) = (t.id, if only { ids.clone() } else { Vec::new() });
                with(|s| s.share_open = false);
                send(this, ctx, None, async move {
                    crate::api::update_tree(
                        id,
                        &TreeUpdate {
                            shared: Some(true),
                            groups: Some(groups),
                            ..Default::default()
                        },
                    )
                    .await
                });
            }
            if t.shared && theme::subtle_button(ui, "共有をやめる").clicked() {
                let id = t.id;
                with(|s| s.share_open = false);
                send(this, ctx, None, async move {
                    crate::api::update_tree(
                        id,
                        &TreeUpdate {
                            shared: Some(false),
                            ..Default::default()
                        },
                    )
                    .await
                });
            }
            if theme::subtle_button(ui, "閉じる").clicked() {
                with(|s| s.share_open = false);
            }
        });
    });
}

/// 論文のカードの「📁 ツリーへ移す ▾」。選んだツリーの番号を返す（自分のツリーだけ。いま見ているツリーは除く）。
pub fn move_menu(ui: &mut egui::Ui, trees: &[TreeInfo], current: i64) -> Option<i64> {
    let mut chosen = None;
    ui.menu_button("\u{E24A} ツリーへ移す ▾", |ui| {
        for t in trees.iter().filter(|t| t.mine && t.id != current) {
            if ui.button(&t.name).clicked() {
                chosen = Some(t.id);
                ui.close();
            }
        }
        if trees.iter().all(|t| !t.mine || t.id == current) {
            ui.label(
                RichText::new("移せるツリーはありません（「＋ 新しいツリー」で作れます）")
                    .size(crate::theme::caption()),
            );
        }
    });
    chosen
}
