//! ⚙ の「👥 アカウント管理」（#101・#102）。左にメンバー・グループの一覧、右にその中身を出す。
//!
//! - 左: 「📊 ダッシュボード」「💾 バックアップ」（Web アプリのアドミンだけ）、メンバー（Web アプリのアドミンだけ）、グループ
//! - メンバー: パスワードの再設定・権限・削除、利用者の追加（今までの「利用者の管理」）
//! - グループ: 作る・消す（Web アプリのアドミン）、メンバーを入れる・外す・役割を変える・名前を変える（グループの管理者も）
//! - ダッシュボード（#83）とバックアップ（#103）はここへ移した

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::backup::{BackupSettings, BackupStatus, MAX_KEEP, MIN_KEEP};
use paper_reader_shared::group::{
    GROUP_ADMIN_LABEL, GroupInfo, GroupRole, GroupsResponse, MAX_GROUP_NAME_CHARS, MemberCandidate,
    MemberPut, WEB_ADMIN_LABEL,
};

use crate::account_view::{self, AccountRef};
use crate::theme::{self, Palette};

/// 左の列の幅
const NAV_WIDTH: f32 = 190.0;
/// これより狭ければ、左の列を上に出す（スマホ）
const NARROW: f32 = 560.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Sel {
    #[default]
    Start,
    Dashboard,
    Audit,
    Backup,
    Policy,
    Agent,
    Member(i64),
    AddMember,
    Group(i64),
    NewGroup,
}

#[derive(Default)]
struct State {
    sel: Sel,
    groups: Option<GroupsResponse>,
    groups_loading: bool,
    message: Option<(bool, String)>,
    candidates: Option<Vec<MemberCandidate>>,
    new_group: String,
    rename: Option<(i64, String)>,
    /// メンバーに加える利用者と役割
    add_user: Option<i64>,
    add_admin: bool,
    backup: Option<BackupStatus>,
    backup_loading: bool,
    backup_busy: bool,
    backup_edit: Option<BackupSettings>,
    backup_message: Option<(bool, String)>,
    /// 論文を公開するときの範囲（#101。🔗 の共有のメニュー）
    share_only_groups: bool,
    share_ids: Vec<i64>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

// ───────────── 読み込み ─────────────

fn load_groups(ctx: &egui::Context) {
    with(|s| s.groups_loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_groups().await;
        with(|s| {
            s.groups_loading = false;
            match r {
                Ok(g) => s.groups = Some(g),
                Err(e) => s.message = Some((false, e)),
            }
        });
        ctx.request_repaint();
    });
}

fn load_candidates(ctx: &egui::Context) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Ok(c) = crate::api::fetch_member_candidates().await {
            with(|s| s.candidates = Some(c));
            ctx.request_repaint();
        }
    });
}

fn load_backup(ctx: &egui::Context) {
    with(|s| s.backup_loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_backup().await;
        with(|s| {
            s.backup_loading = false;
            match r {
                Ok(b) => {
                    s.backup_edit = Some(b.settings.clone());
                    s.backup = Some(b);
                }
                Err(e) => s.backup_message = Some((false, e)),
            }
        });
        ctx.request_repaint();
    });
}

/// 非同期の結果をグループの一覧に反映する。
fn run_group(
    ctx: &egui::Context,
    fut: impl std::future::Future<Output = Result<GroupsResponse, String>> + 'static,
) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = fut.await;
        with(|s| match r {
            Ok(g) => {
                s.groups = Some(g);
                s.message = None;
            }
            Err(e) => s.message = Some((false, e)),
        });
        ctx.request_repaint();
    });
}

// ───────────── 画面 ─────────────

/// 「👥 アカウント管理」の中身。
pub fn page(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    let Some(me) = (match &acct.borrow().phase {
        account_view::Phase::LoggedIn(u) => Some(u.clone()),
        _ => None,
    }) else {
        return;
    };
    if with(|s| s.groups.is_none() && !s.groups_loading) {
        load_groups(&ctx);
    }
    if me.admin {
        account_view::ensure_users(acct, &ctx);
    }
    let groups = with(|s| s.groups.clone()).unwrap_or_default();
    let narrow = ui.available_width() < NARROW;
    if narrow {
        nav_compact(acct, ui, p, me.admin, &groups);
        ui.separator();
        detail(acct, ui, p, &me, &groups);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(NAV_WIDTH, 0.0),
            egui::Layout::top_down_justified(egui::Align::Min),
            |ui| {
                ui.set_width(NAV_WIDTH);
                nav(acct, ui, p, me.admin, &groups);
            },
        );
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            detail(acct, ui, p, &me, &groups);
        });
    });
}

fn item(ui: &mut egui::Ui, p: &Palette, selected: bool, label: &str) -> bool {
    ui.add(egui::Button::selectable(
        selected,
        RichText::new(label)
            .size(crate::theme::body())
            .color(if selected { p.strong } else { p.text }),
    ))
    .clicked()
}

fn heading(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(text)
            .size(crate::theme::caption())
            .color(p.weak),
    );
}

/// 左の列（PC）。
fn nav(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette, admin: bool, groups: &GroupsResponse) {
    let sel = with(|s| s.sel);
    let mut chosen = None;
    if admin {
        if item(ui, p, sel == Sel::Dashboard, "\u{E150} ダッシュボード") {
            chosen = Some(Sel::Dashboard);
        }
        if item(ui, p, sel == Sel::Audit, "\u{E198} 操作の記録") {
            chosen = Some(Sel::Audit);
        }
        if item(ui, p, sel == Sel::Policy, "\u{E2E2} 共有の決まり") {
            chosen = Some(Sel::Policy);
        }
        if item(ui, p, sel == Sel::Agent, "\u{E6A2} AI エージェント") {
            chosen = Some(Sel::Agent);
        }
        if item(ui, p, sel == Sel::Backup, "\u{E248} バックアップ") {
            chosen = Some(Sel::Backup);
        }
        heading(ui, p, "メンバー");
        for u in account_view::user_list(acct) {
            let mark = if u.admin { " ★" } else { "" };
            if item(
                ui,
                p,
                sel == Sel::Member(u.id),
                &format!("\u{E4C2} {}{mark}", u.name),
            ) {
                chosen = Some(Sel::Member(u.id));
            }
        }
        if item(ui, p, sel == Sel::AddMember, "＋ メンバーを追加") {
            chosen = Some(Sel::AddMember);
        }
    }
    heading(ui, p, "グループ");
    for g in &groups.groups {
        if item(
            ui,
            p,
            sel == Sel::Group(g.id),
            &format!("\u{E4D6} {}（{}）", g.name, g.members.len()),
        ) {
            chosen = Some(Sel::Group(g.id));
        }
    }
    if groups.groups.is_empty() {
        ui.label(
            RichText::new("入っているグループはありません")
                .size(crate::theme::caption())
                .color(p.weak),
        );
    }
    if groups.can_create && item(ui, p, sel == Sel::NewGroup, "＋ グループを作る") {
        chosen = Some(Sel::NewGroup);
    }
    if let Some(c) = chosen {
        with(|s| {
            s.sel = c;
            s.message = None;
        });
    }
}

/// 左の列（スマホ）: 選ぶ欄を折りたたんで上に出す。
fn nav_compact(
    acct: &AccountRef,
    ui: &mut egui::Ui,
    p: &Palette,
    admin: bool,
    groups: &GroupsResponse,
) {
    egui::CollapsingHeader::new(
        RichText::new("\u{E198} メンバー・グループ").size(crate::theme::body()),
    )
    .id_salt("members_nav")
    .default_open(with(|s| s.sel == Sel::Start))
    .show(ui, |ui| nav(acct, ui, p, admin, groups));
}

fn detail(
    acct: &AccountRef,
    ui: &mut egui::Ui,
    p: &Palette,
    me: &paper_reader_shared::account::UserInfo,
    groups: &GroupsResponse,
) {
    let ctx = ui.ctx().clone();
    if let Some((ok, m)) = with(|s| s.message.clone()) {
        ui.label(RichText::new(m).color(if ok { p.ok } else { p.error }));
    }
    match with(|s| s.sel) {
        Sel::Start => start(ui, p, me.admin),
        Sel::Dashboard if me.admin => crate::dashboard_view::show(ui, p),
        Sel::Audit if me.admin => crate::audit_view::show(ui, p),
        Sel::Policy if me.admin => {
            theme::section_title(ui, "\u{E2E2} 共有の決まり");
            ui.label(
                RichText::new("全員への公開と、リンクだけの共有に効きます。グループごとの決まりは、各グループの画面で決めます")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if let Some(next) =
                crate::governance_view::policy_editor(ui, p, "policy_everyone", groups.everyone)
            {
                run_group(&ctx, async move {
                    crate::api::put_share_policy(None, &next).await
                });
            }
        }
        Sel::Agent if me.admin => crate::agent_policy_view::show(ui, p),
        Sel::Backup if me.admin => backup_page(ui, p, &ctx),
        Sel::Member(id) if me.admin => member_detail(acct, ui, p, me.id, id, groups),
        Sel::AddMember if me.admin => {
            theme::section_title(ui, "メンバーを追加");
            account_view::users_panel(acct, ui, p, me.id, Some(-1), true);
        }
        Sel::Group(id) => match groups.groups.iter().find(|g| g.id == id) {
            Some(g) => group_detail(ui, p, &ctx, g, groups.can_create),
            None => start(ui, p, me.admin),
        },
        Sel::NewGroup if groups.can_create => new_group(ui, p, &ctx),
        _ => start(ui, p, me.admin),
    }
}

fn start(ui: &mut egui::Ui, p: &Palette, admin: bool) {
    theme::section_title(ui, "\u{E4D6} アカウント管理");
    ui.label(
        RichText::new(if admin {
            format!(
                "左からメンバー・グループを選びます。{WEB_ADMIN_LABEL}（★）は、メンバーとグループの管理・ダッシュボード・バックアップを使えます。\
                 グループに入れたメンバーだけに、論文の公開や論文グラフのツリーを共有できます"
            )
        } else {
            format!(
                "入っているグループと、そのメンバーを見られます。{GROUP_ADMIN_LABEL}はメンバーを入れる・外すができます。\
                 論文の公開や論文グラフのツリーは、グループを選んで共有できます"
            )
        })
        .size(crate::theme::caption())
        .color(p.weak),
    );
}

// ───────────── メンバー ─────────────

fn member_detail(
    acct: &AccountRef,
    ui: &mut egui::Ui,
    p: &Palette,
    me: i64,
    id: i64,
    groups: &GroupsResponse,
) {
    let Some(user) = account_view::user_list(acct)
        .into_iter()
        .find(|u| u.id == id)
    else {
        ui.label(RichText::new("この利用者は見つかりません").color(p.weak));
        return;
    };
    theme::section_title(ui, &format!("\u{E4C2} {}", user.name));
    ui.horizontal_wrapped(|ui| {
        if user.admin {
            theme::chip(ui, WEB_ADMIN_LABEL, p.accent, p.accent_soft);
        }
        for g in groups
            .groups
            .iter()
            .filter(|g| g.members.iter().any(|m| m.user_id == id))
        {
            let admin = g
                .members
                .iter()
                .any(|m| m.user_id == id && m.role == GroupRole::Admin);
            let label = if admin {
                format!("\u{E4D6} {}（{GROUP_ADMIN_LABEL}）", g.name)
            } else {
                format!("\u{E4D6} {}", g.name)
            };
            theme::chip(ui, &label, p.ok, p.ok.gamma_multiply(0.12));
        }
    });
    ui.add_space(6.0);
    account_view::users_panel(acct, ui, p, me, Some(id), false);
}

// ───────────── グループ ─────────────

fn new_group(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    theme::section_title(ui, "グループを作る");
    let mut name = with(|s| s.new_group.clone());
    ui.horizontal_wrapped(|ui| {
        theme::add_text_edit(
            ui,
            crate::text_field::TextField::singleline(&mut name)
                .hint_text("グループの名前（例: 材料班）")
                .char_limit(MAX_GROUP_NAME_CHARS)
                .desired_width(220.0),
        );
        if theme::primary_button(ui, "作る", !name.trim().is_empty()).clicked() {
            let n = name.clone();
            name.clear();
            run_group(ctx, async move { crate::api::create_group(&n).await });
        }
    });
    with(|s| s.new_group = name);
    ui.label(
        RichText::new("作ったら、グループを選んでメンバーを入れます。グループの管理者を決めると、その人がメンバーを管理できます")
            .size(crate::theme::caption())
            .color(p.weak),
    );
}

fn group_detail(
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
    g: &GroupInfo,
    web_admin: bool,
) {
    if g.can_manage && with(|s| s.candidates.is_none()) {
        load_candidates(ctx);
    }
    // 名前（直せる人には ✎）
    let renaming = with(|s| s.rename.clone()).filter(|(id, _)| *id == g.id);
    match renaming {
        Some((_, mut text)) => {
            ui.horizontal_wrapped(|ui| {
                theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut text)
                        .char_limit(MAX_GROUP_NAME_CHARS)
                        .desired_width(220.0),
                );
                if theme::primary_button(ui, "保存", !text.trim().is_empty()).clicked() {
                    let (id, n) = (g.id, text.clone());
                    with(|s| s.rename = None);
                    run_group(ctx, async move { crate::api::rename_group(id, &n).await });
                } else if theme::subtle_button(ui, "やめる").clicked() {
                    with(|s| s.rename = None);
                } else {
                    with(|s| s.rename = Some((g.id, text)));
                }
            });
        }
        None => {
            ui.horizontal_wrapped(|ui| {
                theme::section_title(ui, &format!("\u{E4D6} {}", g.name));
                if g.can_manage && theme::subtle_button(ui, "\u{E3B4} 名前").clicked() {
                    with(|s| s.rename = Some((g.id, g.name.clone())));
                }
                if web_admin
                    && theme::confirm_delete_button(
                        ui,
                        ("group_delete", g.id),
                        "\u{E4A6} グループを削除",
                        "グループを削除します。このグループだけに公開した論文は取り消され、このグループだけに共有したツリーは自分だけに戻ります（全員には見せません）。",
                        true,
                    )
                {
                    let id = g.id;
                    with(|s| s.sel = Sel::Start);
                    run_group(ctx, async move { crate::api::delete_group(id).await });
                }
            });
        }
    }
    ui.label(
        RichText::new(match g.my_role {
            Some(r) => format!("あなたの役割: {}", r.label()),
            None => format!("あなたは入っていません（{WEB_ADMIN_LABEL}として見ています）"),
        })
        .size(crate::theme::caption())
        .color(p.weak),
    );
    ui.add_space(6.0);
    for m in &g.members {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("\u{E4C2} {}", m.name)).color(p.strong));
            if m.web_admin {
                theme::chip(ui, WEB_ADMIN_LABEL, p.accent, p.accent_soft);
            }
            let (label, color, bg) = match m.role {
                GroupRole::Admin => (GROUP_ADMIN_LABEL, p.ok, p.ok.gamma_multiply(0.15)),
                GroupRole::Member => ("メンバー", p.weak, p.accent_soft),
            };
            theme::chip(ui, label, color, bg);
            if g.can_manage {
                let (toggle, next) = match m.role {
                    GroupRole::Admin => ("メンバーに戻す", GroupRole::Member),
                    GroupRole::Member => ("グループの管理者にする", GroupRole::Admin),
                };
                if theme::subtle_button(ui, toggle).clicked() {
                    let (id, req) = (g.id, MemberPut { user_id: m.user_id, role: next });
                    run_group(ctx, async move { crate::api::put_group_member(id, &req).await });
                }
                if theme::confirm_button(
                    ui,
                    ("member_remove", g.id, m.user_id),
                    "外す",
                    "本当に外す",
                    "このメンバーをグループから外します（すでに共有したものは、このグループには見えなくなります）。",
                    true,
                ) {
                    let (id, uid) = (g.id, m.user_id);
                    run_group(ctx, async move { crate::api::delete_group_member(id, uid).await });
                }
            }
        });
    }
    if g.members.is_empty() {
        ui.label(
            RichText::new("メンバーはまだいません")
                .size(crate::theme::caption())
                .color(p.weak),
        );
    }
    if g.can_manage {
        ui.add_space(8.0);
        add_member(ui, p, ctx, g);
        ui.add_space(8.0);
        ui.label(RichText::new("共有の決まり").strong().color(p.strong));
        if let Some(next) = crate::governance_view::policy_editor(ui, p, ("policy", g.id), g.policy)
        {
            let id = g.id;
            run_group(ctx, async move {
                crate::api::put_share_policy(Some(id), &next).await
            });
        }
    } else if let Some(me) = g.my_role {
        // 自分が抜ける（管理者でなくても）
        ui.add_space(8.0);
        let _ = me;
    }
}

fn add_member(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, g: &GroupInfo) {
    ui.label(RichText::new("メンバーを入れる").strong().color(p.strong));
    let candidates: Vec<MemberCandidate> = with(|s| s.candidates.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !g.members.iter().any(|m| m.user_id == c.id))
        .collect();
    if candidates.is_empty() {
        ui.label(
            RichText::new("入れられる利用者はいません")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        return;
    }
    let mut picked = with(|s| s.add_user).filter(|id| candidates.iter().any(|c| c.id == *id));
    let mut admin = with(|s| s.add_admin);
    ui.horizontal_wrapped(|ui| {
        let shown = candidates
            .iter()
            .find(|c| Some(c.id) == picked)
            .map_or("利用者を選ぶ", |c| c.name.as_str());
        egui::ComboBox::from_id_salt(("add_member", g.id))
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for c in &candidates {
                    ui.selectable_value(&mut picked, Some(c.id), &c.name);
                }
            });
        ui.checkbox(&mut admin, GROUP_ADMIN_LABEL);
        if theme::primary_button(ui, "＋ 入れる", picked.is_some()).clicked()
            && let Some(user_id) = picked
        {
            let role = if admin {
                GroupRole::Admin
            } else {
                GroupRole::Member
            };
            let (id, req) = (g.id, MemberPut { user_id, role });
            picked = None;
            run_group(
                ctx,
                async move { crate::api::put_group_member(id, &req).await },
            );
        }
    });
    with(|s| {
        s.add_user = picked;
        s.add_admin = admin;
    });
}

// ───────────── バックアップ ─────────────

fn backup_page(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    if with(|s| s.backup.is_none() && !s.backup_loading) {
        load_backup(ctx);
    }
    theme::section_title(ui, "\u{E248} バックアップ");
    ui.label(
        RichText::new(
            "毎日、決めた時刻（日本時間）に、データベース（論文・PDF・メモ・利用者など全部）を 1 つのファイルとして書き出します。\
             テーブルを足してもそのまま写せるので、開発を妨げません。古いものから削除して、残す数だけ持ちます",
        )
        .size(crate::theme::caption())
        .color(p.weak),
    );
    let Some(status) = with(|s| s.backup.clone()) else {
        ui.spinner();
        return;
    };
    let mut edit = with(|s| s.backup_edit.clone()).unwrap_or_else(|| status.settings.clone());
    ui.add_space(6.0);
    theme::card(ui, |ui| {
        ui.checkbox(&mut edit.enabled, "毎日バックアップする");
        ui.horizontal_wrapped(|ui| {
            ui.label("時刻");
            theme::add_text_edit(
                ui,
                crate::text_field::TextField::singleline(&mut edit.time)
                    .hint_text("03:00")
                    .char_limit(5)
                    .desired_width(70.0),
            );
            ui.label("残す数");
            let mut keep = i64::from(edit.keep);
            crate::text_field::number(
                ui,
                "backup_keep",
                &mut keep,
                i64::from(MIN_KEEP)..=i64::from(MAX_KEEP),
            );
            edit.keep = u32::try_from(keep).unwrap_or(MIN_KEEP);
            ui.label("個");
        });
        let changed = edit != status.settings;
        ui.horizontal_wrapped(|ui| {
            let busy = with(|s| s.backup_busy);
            if theme::primary_button(ui, "設定を保存", changed && !busy).clicked() {
                send_backup(ctx, BackupCall::Save(edit.clone()));
            }
            if theme::subtle_button(ui, "\u{E248} 今すぐバックアップ").clicked() && !busy {
                send_backup(ctx, BackupCall::Run);
            }
            if busy {
                ui.spinner();
            }
        });
        match status.next_run_at {
            Some(at) => ui.label(
                RichText::new(format!("次の予定: {}", crate::app::format_time(at)))
                    .size(crate::theme::caption())
                    .color(p.text),
            ),
            None => ui.label(
                RichText::new("自動のバックアップは止めています")
                    .size(crate::theme::caption())
                    .color(p.weak),
            ),
        };
        if let Some(last) = &status.last {
            ui.label(
                RichText::new(format!(
                    "最後の実行（{}）: {}{}",
                    crate::app::format_time(last.at),
                    if last.ok {
                        "できました "
                    } else {
                        "失敗 "
                    },
                    last.message
                ))
                .size(crate::theme::caption())
                .color(if last.ok { p.ok } else { p.error }),
            );
        }
    });
    with(|s| s.backup_edit = Some(edit));
    if let Some((ok, m)) = with(|s| s.backup_message.clone()) {
        ui.label(RichText::new(m).color(if ok { p.ok } else { p.error }));
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(format!("置き場所: {}", status.dir))
            .size(crate::theme::caption())
            .monospace()
            .color(p.weak),
    );
    if status.files.is_empty() {
        ui.label(
            RichText::new("まだバックアップはありません")
                .size(crate::theme::caption())
                .color(p.weak),
        );
    }
    for f in &status.files {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(&f.name)
                    .monospace()
                    .size(crate::theme::caption())
                    .color(p.text),
            );
            ui.label(
                RichText::new(format!(
                    "{}・{}",
                    crate::app::format_bytes(f.size as i64),
                    crate::app::format_time(f.created_at)
                ))
                .size(crate::theme::caption())
                .color(p.weak),
            );
        });
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "戻すとき: サーバーを止め、バックアップのファイルを data/app.db に置き換えて（古い app.db-wal・app.db-shm は消す）、もう一度起動します。手順は docs/usage.md にあります",
        )
        .size(crate::theme::caption())
        .color(p.weak),
    );
}

enum BackupCall {
    Save(BackupSettings),
    Run,
}

fn send_backup(ctx: &egui::Context, call: BackupCall) {
    with(|s| {
        s.backup_busy = true;
        s.backup_message = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let (r, done) = match call {
            BackupCall::Save(s) => (crate::api::put_backup(&s).await, "設定を保存しました"),
            BackupCall::Run => (
                crate::api::run_backup().await,
                "バックアップを書き出しました",
            ),
        };
        with(|s| {
            s.backup_busy = false;
            match r {
                Ok(b) => {
                    s.backup_edit = Some(b.settings.clone());
                    s.backup = Some(b);
                    s.backup_message = Some((true, done.into()));
                }
                Err(e) => s.backup_message = Some((false, e)),
            }
        });
        ctx.request_repaint();
    });
}

/// 他の画面（共有の範囲の選択）が使う、グループの一覧の読み込み済みの写し。
pub fn cached_groups() -> Vec<GroupInfo> {
    with(|s| {
        s.groups
            .as_ref()
            .map(|g| g.groups.clone())
            .unwrap_or_default()
    })
}

/// グループの一覧をまだ読んでいなければ読む。
pub fn ensure_groups(ctx: &egui::Context) {
    if with(|s| s.groups.is_none() && !s.groups_loading) {
        load_groups(ctx);
    }
}

/// 共有の範囲を選ぶ部品（#101）: 全員か、選んだグループだけ。`ids` は選んだグループの番号。
pub fn scope_picker(
    ui: &mut egui::Ui,
    p: &Palette,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    only_groups: &mut bool,
    ids: &mut Vec<i64>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(only_groups, false, "全員");
        ui.selectable_value(only_groups, true, "グループだけ");
    });
    if *only_groups {
        group_checks(ui, p, id_salt, ids);
    }
}

/// 入っているグループから選ぶ。
pub fn group_checks(
    ui: &mut egui::Ui,
    p: &Palette,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    ids: &mut Vec<i64>,
) {
    let groups = cached_groups();
    // 入っているグループがなければ選べない（全員に見えてしまわないよう、空のままでは共有しない）
    let own: Vec<&GroupInfo> = groups.iter().collect();
    if own.is_empty() {
        ui.label(
            RichText::new("入っているグループがありません。「\u{E4D6} アカウント管理」でグループに入れてもらってください")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        return;
    }
    ids.retain(|id| own.iter().any(|g| g.id == *id));
    ui.push_id(id_salt, |ui| {
        for g in own {
            let mut on = ids.contains(&g.id);
            if ui
                .checkbox(
                    &mut on,
                    format!("\u{E4D6} {}（{} 人）", g.name, g.members.len()),
                )
                .changed()
            {
                if on {
                    ids.push(g.id);
                } else {
                    ids.retain(|x| *x != g.id);
                }
            }
        }
    });
    if ids.is_empty() {
        ui.label(
            RichText::new("グループを 1 つ以上選んでください")
                .size(crate::theme::caption())
                .color(p.error),
        );
    }
}

/// 🔗 の共有のメニューの「公開の範囲」。選んだグループの番号（全員なら空）と、公開してよいか（グループだけで 0 個は不可）を返す。
pub fn share_scope(ui: &mut egui::Ui, p: &Palette) -> (Vec<i64>, bool) {
    ensure_groups(ui.ctx());
    let (mut only, mut ids) = with(|s| (s.share_only_groups, s.share_ids.clone()));
    // 入っているグループが無ければ、選ぶ欄は出さない（全員に公開するだけ）
    if cached_groups().is_empty() {
        return (Vec::new(), true);
    }
    ui.label(
        RichText::new("公開の範囲")
            .size(crate::theme::caption())
            .color(p.weak),
    );
    scope_picker(ui, p, "share_scope", &mut only, &mut ids);
    with(|s| {
        s.share_only_groups = only;
        s.share_ids = ids.clone();
    });
    if only {
        (ids.clone(), !ids.is_empty())
    } else {
        (Vec::new(), true)
    }
}

/// 選んだ範囲（空なら全員）の共有の決まり。
pub fn policy_of(ids: &[i64]) -> paper_reader_shared::governance::SharePolicy {
    with(|s| {
        let Some(g) = &s.groups else {
            return Default::default();
        };
        if ids.is_empty() {
            return g.everyone;
        }
        g.groups.iter().filter(|x| ids.contains(&x.id)).fold(
            Default::default(),
            |acc: paper_reader_shared::governance::SharePolicy, x| acc.stricter(x.policy),
        )
    })
}
