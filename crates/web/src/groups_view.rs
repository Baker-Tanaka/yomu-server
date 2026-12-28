//! 論文ライブラリの「👪 共有グループ」（#106）と、共有グループの画面のリンク集（#107）。
//!
//! - 一覧: 自分が入っている共有グループ（Web アプリのアドミンはすべて）。押すとそのグループの画面へ
//! - グループの画面: メンバー、リンク集（Teams・共有フォルダなど）、このグループに公開された論文・共有されたツリー・系統図
//! - メンバーの管理は「👥 アカウント管理」（members_view.rs）で行う

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui::{self, RichText};
use paper_reader_shared::group::GroupInfo;
use paper_reader_shared::group_link::{GroupLink, GroupLinkPut, LinkOpen, link_kind, link_open};
use paper_reader_shared::listing::in_group;
use paper_reader_shared::publish::PublishKind;

use crate::library_view::{Action, LibraryView};
use crate::state::SharedRef;
use crate::theme::{self, Palette};

#[derive(Default)]
struct Links {
    items: Vec<GroupLink>,
    loading: bool,
    loaded: bool,
    error: Option<String>,
}

#[derive(Default)]
struct State {
    links: HashMap<i64, Links>,
    /// 登録の入力（名前・URL・ひとこと）と誤り
    form: GroupLinkPut,
    form_error: Option<String>,
    saving: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 共有グループの件数（サイドバーに出す。読んでいなければ None）。
pub fn count() -> Option<usize> {
    let groups = crate::members_view::cached_groups();
    (!groups.is_empty()).then_some(groups.len())
}

/// グループの画面を開く（ほかの画面から）。
pub fn open_group(this: &SharedRef, ctx: &egui::Context, id: i64) {
    this.borrow_mut().library.group = Some(id);
    with(|s| {
        if let Some(l) = s.links.get_mut(&id) {
            l.loaded = false;
        }
    });
    crate::library_view::set_view(this, ctx, LibraryView::Groups);
}

fn load_links(ctx: &egui::Context, group: i64) {
    with(|s| {
        let l = s.links.entry(group).or_default();
        l.loading = true;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_group_links(group).await;
        apply_links(group, result);
        ctx.request_repaint();
    });
}

fn apply_links(
    group: i64,
    result: Result<paper_reader_shared::group_link::GroupLinksResponse, String>,
) {
    with(|s| {
        let l = s.links.entry(group).or_default();
        l.loading = false;
        l.loaded = true;
        match result {
            Ok(r) => {
                l.items = r.links;
                l.error = None;
            }
            Err(e) => l.error = Some(e),
        }
    });
}

/// 「👪 共有グループ」の画面（一覧か、選んだグループ）。
pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    crate::members_view::ensure_groups(ui.ctx());
    let groups = crate::members_view::cached_groups();
    let selected = this.borrow().library.group;
    match selected.and_then(|id| groups.iter().find(|g| g.id == id)) {
        Some(g) => group_page(this, ui, p, g, actions),
        None => list(this, ui, p, &groups),
    }
}

fn list(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, groups: &[GroupInfo]) {
    if groups.is_empty() {
        crate::theme::empty_state(
            ui,
            "\u{E68E}",
            "グループに入ると、メンバーだけに共有できます",
            "Webアプリのアドミンかグループの管理者に、\u{E272} の「アカウント管理」でグループに入れてもらってください",
            None,
        );
        let _ = (this, p);
        return;
    }
    for g in groups {
        let resp = theme::card_button(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("\u{E68E} {}", g.name))
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                );
                ui.label(
                    RichText::new(format!("{} 人", g.members.len()))
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                if let Some(role) = g.my_role {
                    theme::chip(ui, role.label(), p.accent, p.accent_soft);
                }
            });
            let names = g
                .members
                .iter()
                .take(8)
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join("・");
            ui.label(
                RichText::new(names)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        });
        if resp.on_hover_text("このグループの画面を開きます").clicked() {
            open_group(this, ui.ctx(), g.id);
        }
        ui.add_space(6.0);
    }
}

fn section(ui: &mut egui::Ui, p: &Palette, title: &str) {
    ui.add_space(12.0);
    ui.label(
        RichText::new(title)
            .size(crate::theme::body())
            .strong()
            .color(p.strong),
    );
    ui.add_space(4.0);
}

fn group_page(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    g: &GroupInfo,
    actions: &mut Vec<Action>,
) {
    let ctx = ui.ctx().clone();
    if theme::subtle_button(ui, "← 共有グループの一覧").clicked() {
        this.borrow_mut().library.group = None;
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("\u{E68E} {}", g.name))
                .size(crate::theme::heading())
                .strong()
                .color(p.strong),
        );
        if let Some(role) = g.my_role {
            theme::chip(ui, role.label(), p.accent, p.accent_soft);
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("メンバー:")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        for m in &g.members {
            let label = if m.role == paper_reader_shared::group::GroupRole::Admin {
                format!("★ {}", m.name)
            } else {
                m.name.clone()
            };
            theme::chip(ui, &label, p.text, p.card_stroke.gamma_multiply(0.4));
        }
    });
    if g.can_manage {
        ui.label(
            RichText::new(
                "メンバーの追加・役割の変更は \u{E272} の「\u{E4D6} アカウント管理」でできます",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
    }

    section(ui, p, "\u{E2E2} リンク集");
    links_section(this, ui, p, g.id);

    section(ui, p, "\u{E17C} 抄読会");
    crate::discussion_view::group_section(this, ui, p, g.id);

    section(ui, p, "\u{E23A} このグループに公開された論文");
    let shares: Vec<_> = this
        .borrow()
        .library
        .shares
        .iter()
        .filter(|e| e.listed && in_group(&e.group_ids, Some(g.id)))
        .cloned()
        .collect();
    if shares.is_empty() {
        weak(
            ui,
            p,
            "まだありません。論文の「\u{E4D6} 公開する…」で範囲にこのグループを選ぶと、ここに並びます",
        );
    }
    for e in shares {
        theme::card(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(&e.title)
                        .size(crate::theme::body())
                        .color(p.strong),
                )
                .wrap(),
            );
            let mut meta = format!("{}・{}", e.owner, crate::app::format_time(e.created_at));
            if !e.note.is_empty() {
                meta = format!("{meta}・{}", e.note);
            }
            ui.label(
                RichText::new(meta)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if theme::primary_button(ui, "読む", true).clicked() {
                actions.push(match e.kind {
                    PublishKind::Pdf => Action::OpenSharedPdf(e.ref_id.clone()),
                    _ => Action::Open(e.ref_id.clone()),
                });
            }
        });
        ui.add_space(4.0);
    }

    section(ui, p, "\u{E24A} このグループに共有された論文グラフのツリー");
    let trees: Vec<_> = this
        .borrow()
        .library
        .trees
        .iter()
        .filter(|t| t.shared && in_group(&t.groups, Some(g.id)))
        .cloned()
        .collect();
    if trees.is_empty() {
        weak(
            ui,
            p,
            "まだありません。「Sheaf」から開く論文グラフの「\u{E24A} ツリー」の共有で、範囲にこのグループを選ぶと並びます",
        );
    }
    for t in trees {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("\u{E24A} {}（{} 本）", t.name, t.count))
                    .size(crate::theme::body())
                    .color(p.text),
            );
            ui.label(
                RichText::new(&t.owner)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if theme::subtle_button(ui, "\u{EB58} 論文グラフで開く").clicked() {
                crate::lineage_view::set_active(false);
                crate::tree_bar::select(this, &ctx, t.id);
                actions.push(Action::SetView(LibraryView::Graph));
            }
        });
    }

    section(ui, p, "\u{E67C} このグループに共有された系統図");
    let charts: Vec<_> = crate::lineage_view::cached_list(&ctx)
        .into_iter()
        .filter(|c| c.shared && in_group(&c.groups, Some(g.id)))
        .collect();
    if charts.is_empty() {
        weak(
            ui,
            p,
            "まだありません。「Sheaf」から開く論文グラフの「\u{E67C} 系統図」の共有で、範囲にこのグループを選ぶと並びます",
        );
    }
    for c in charts {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("\u{E67C} {}（{} 件）", c.title, c.papers))
                    .size(crate::theme::body())
                    .color(p.text),
            );
            ui.label(
                RichText::new(&c.owner)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if theme::subtle_button(ui, "開く").clicked() {
                crate::lineage_view::open_chart(&ctx, c.id);
                actions.push(Action::SetView(LibraryView::Graph));
            }
        });
    }
}

fn weak(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(
        RichText::new(text)
            .size(crate::theme::caption())
            .color(p.weak),
    );
}

/// リンク集（#107）: 一覧（開く・コピー・消す）と登録の欄。
fn links_section(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, group: i64) {
    let ctx = ui.ctx().clone();
    let (needs_load, items, loading, error) = with(|s| {
        let l = s.links.entry(group).or_default();
        (
            !l.loaded && !l.loading,
            l.items.clone(),
            l.loading,
            l.error.clone(),
        )
    });
    if needs_load {
        load_links(&ctx, group);
    }
    if let Some(e) = error {
        crate::app::notice(ui, p, &e);
    }
    if items.is_empty() && loading {
        ui.spinner();
    } else if items.is_empty() {
        weak(
            ui,
            p,
            "まだリンクはありません。Teams のチーム・共有フォルダ・資料の置き場などを登録しておくと、メンバーがここから開けます",
        );
    }
    if let Some((ok, m)) = this.borrow().share_message.clone() {
        ui.label(RichText::new(m).size(crate::theme::caption()).color(if ok {
            p.ok
        } else {
            p.error
        }));
    }
    for link in &items {
        theme::card(ui, |ui| {
            let (icon, kind) = link_kind(&link.url);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{icon} {}", link.title))
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                );
                theme::chip(ui, kind, p.weak, p.card_stroke.gamma_multiply(0.4));
            });
            ui.add(
                egui::Label::new(
                    RichText::new(&link.url)
                        .size(crate::theme::caption())
                        .color(p.weak),
                )
                .wrap(),
            );
            if !link.note.is_empty() {
                ui.label(
                    RichText::new(&link.note)
                        .size(crate::theme::caption())
                        .color(p.text),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if link_open(&link.url) == LinkOpen::Browser {
                    if theme::primary_button(ui, "↗ 開く", true)
                        .on_hover_text("ブラウザーの新しいタブで開きます")
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(&link.url));
                    }
                } else {
                    ui.label(
                        RichText::new("ブラウザーからは開けないので、コピーしてエクスプローラー・Finder・Teams に貼ってください")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                }
                if theme::subtle_button(ui, "\u{E198} コピー").clicked() {
                    crate::state::copy_to_clipboard(this, &ctx, link.url.clone());
                }
                ui.label(
                    RichText::new(format!(
                        "{}・{}",
                        link.added_by,
                        crate::app::format_time(link.created_at)
                    ))
                    .size(crate::theme::caption())
                    .color(p.weak),
                );
                if link.can_delete
                    && theme::confirm_delete_button(
                        ui,
                        ("group_link", link.id),
                        "削除",
                        "このリンクをリンク集から削除します",
                        true,
                    )
                {
                    let ctx = ctx.clone();
                    let id = link.id;
                    wasm_bindgen_futures::spawn_local(async move {
                        let r = crate::api::delete_group_link(group, id).await;
                        apply_links(group, r);
                        ctx.request_repaint();
                    });
                }
            });
        });
        ui.add_space(4.0);
    }
    add_form(ui, p, group);
}

fn add_form(ui: &mut egui::Ui, p: &Palette, group: i64) {
    let ctx = ui.ctx().clone();
    let (mut form, error, saving) = with(|s| (s.form.clone(), s.form_error.clone(), s.saving));
    egui::CollapsingHeader::new(RichText::new("＋ リンクを登録する").color(p.accent))
        .id_salt(("group_link_form", group))
        .show(ui, |ui| {
            egui::Grid::new(("group_link_grid", group))
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    ui.label("名前");
                    ui.add(
                        crate::text_field::TextField::singleline(&mut form.title)
                            .hint_text("例: 研究室の Teams")
                            .desired_width(280.0),
                    );
                    ui.end_row();
                    ui.label("URL・場所");
                    ui.add(
                        crate::text_field::TextField::singleline(&mut form.url)
                            .hint_text("https://… か \\\\server\\share")
                            .desired_width(280.0),
                    );
                    ui.end_row();
                    ui.label("ひとこと");
                    ui.add(
                        crate::text_field::TextField::singleline(&mut form.note)
                            .hint_text("任意")
                            .desired_width(280.0),
                    );
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "https・http の URL、共有フォルダ（\\\\server\\share・smb://・file://）、Teams（msteams:）を登録できます。グループのメンバー全員に見えます",
                )
                .size(crate::theme::caption())
                .color(p.weak),
            );
            if let Some(e) = &error {
                ui.label(RichText::new(e).size(crate::theme::caption()).color(p.error));
            }
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "＋ 登録", !saving && !form.url.trim().is_empty())
                    .clicked()
                {
                    match paper_reader_shared::group_link::normalize_link(&form) {
                        Err(e) => with(|s| s.form_error = Some(e)),
                        Ok(put) => {
                            with(|s| {
                                s.saving = true;
                                s.form_error = None;
                            });
                            let ctx = ctx.clone();
                            wasm_bindgen_futures::spawn_local(async move {
                                let r = crate::api::add_group_link(group, &put).await;
                                let ok = r.is_ok();
                                let err = r.as_ref().err().cloned();
                                if ok {
                                    apply_links(group, r);
                                }
                                with(|s| {
                                    s.saving = false;
                                    if ok {
                                        s.form = GroupLinkPut::default();
                                    } else {
                                        s.form_error = err;
                                    }
                                });
                                ctx.request_repaint();
                            });
                        }
                    }
                }
                if saving {
                    ui.spinner();
                }
            });
        });
    with(|s| {
        if !s.saving {
            s.form = form;
        }
    });
}
