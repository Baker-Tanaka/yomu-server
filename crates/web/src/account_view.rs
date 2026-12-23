//! アカウント: ログイン・初期設定の画面と、\u{E272} のアカウント・利用者の管理。
//!
//! ログインに成功したとき・ログアウトしたときは、ページを読み直して画面の状態を作り直す
//! （前の利用者の単語帳・付箋などを画面に残さないため）。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, RichText};
use paper_reader_shared::account::{
    ChangePasswordRequest, LoginRequest, NewUserRequest, UpdateUserRequest, UserInfo,
    UserListResponse,
};

use crate::theme::{self, Palette};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// サーバーに問い合わせ中
    Checking,
    /// ログインしていない。`setup` なら最初の管理者を作る
    LoggedOut {
        setup: bool,
    },
    LoggedIn(UserInfo),
    /// サーバーに届かない
    Unreachable(String),
}

#[derive(Default)]
struct LoginForm {
    name: String,
    password: String,
    /// 初期設定のときの確認用
    password2: String,
    busy: bool,
    error: Option<String>,
}

#[derive(Default)]
struct PasswordForm {
    open: bool,
    current: String,
    new: String,
    busy: bool,
    /// (成功したか, 文言)
    message: Option<(bool, String)>,
}

#[derive(Default)]
struct UsersAdmin {
    list: Option<UserListResponse>,
    loading: bool,
    message: Option<(bool, String)>,
    new_name: String,
    new_password: String,
    new_admin: bool,
    new_inherit: bool,
    /// パスワードを再設定している利用者
    reset_for: Option<i64>,
    reset_password: String,
    /// 削除を確かめている利用者
    confirm_delete: Option<i64>,
    busy: bool,
}

pub struct Account {
    pub phase: Phase,
    form: LoginForm,
    password: PasswordForm,
    users: UsersAdmin,
    /// \u{E272} の Issue のアカウント・送り先
    pub issue: crate::issue_view::IssuePanel,
}

pub type AccountRef = Rc<RefCell<Account>>;

impl Account {
    pub fn new() -> AccountRef {
        Rc::new(RefCell::new(Self {
            phase: Phase::Checking,
            form: LoginForm::default(),
            password: PasswordForm::default(),
            users: UsersAdmin::default(),
            issue: Default::default(),
        }))
    }

    pub fn logged_in(&self) -> bool {
        matches!(self.phase, Phase::LoggedIn(_))
    }

    pub fn is_admin(&self) -> bool {
        matches!(&self.phase, Phase::LoggedIn(u) if u.admin)
    }
}

fn reload_page() {
    if let Some(w) = web_sys::window() {
        let _ = w.location().reload();
    }
}

/// ログインしているかをサーバーに問い合わせる。
pub fn check(acct: &AccountRef, ctx: &egui::Context) {
    acct.borrow_mut().phase = Phase::Checking;
    let acct = acct.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let phase = match crate::api::fetch_me().await {
            Ok(s) => match s.user {
                Some(u) => Phase::LoggedIn(u),
                None => Phase::LoggedOut {
                    setup: s.setup_required,
                },
            },
            Err(e) => Phase::Unreachable(e),
        };
        // 問い合わせ中に 401 の印が付いても、ここで状態は決まったので消しておく
        let _ = crate::api::take_auth_lost();
        acct.borrow_mut().phase = phase;
        ctx.request_repaint();
    });
}

/// API が 401 を返したら（ログインが切れたら）ログインの画面に切り替える。
pub fn watch_auth_lost(acct: &AccountRef) {
    if crate::api::take_auth_lost() {
        let mut a = acct.borrow_mut();
        if a.logged_in() {
            a.phase = Phase::LoggedOut { setup: false };
            a.form.error = Some(
                "ログインが切れました。もう一度ログインしてください（画面を読み直します）".into(),
            );
        }
    }
}

// ───────────── ログイン・初期設定の画面 ─────────────

/// ログインしていないときの画面（右ペイン全体）。
pub fn login_screen(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette) {
    let phase = acct.borrow().phase.clone();
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new("Yomu")
                .size(crate::theme::heading())
                .strong()
                .color(p.strong),
        );
        ui.label(
            RichText::new("英語論文を読むためのアプリ")
                .size(crate::theme::body())
                .color(p.weak),
        );
    });
    ui.add_space(16.0);
    let setup = match phase {
        Phase::Checking => {
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label(RichText::new("確認しています…").color(p.weak));
            });
            return;
        }
        Phase::Unreachable(e) => {
            crate::app::notice(ui, p, &format!("サーバーに接続できません: {e}"));
            if ui.button("もう一度試す").clicked() {
                check(acct, ui.ctx());
            }
            return;
        }
        Phase::LoggedIn(_) => return,
        Phase::LoggedOut { setup } => setup,
    };

    theme::card(ui, |ui| {
        ui.set_max_width(420.0);
        if setup {
            theme::section_title(ui, "はじめにWebアプリのアドミンを作ります");
            ui.label(
                RichText::new(
                    "まだ利用者がいません。最初のWebアプリのアドミンの利用者名とパスワードを決めてください。\
                     Webアプリのアドミンは \u{E272} から利用者を追加できます（これまでの単語帳・付箋などは、\
                     利用者を追加するときに引き継ぐ先を選べます）。",
                )
                .color(p.text),
            );
        } else {
            theme::section_title(ui, "ログイン");
        }
        ui.add_space(8.0);
        let mut a = acct.borrow_mut();
        let busy = a.form.busy;
        egui::Grid::new("login_form")
            .num_columns(2)
            .spacing([8.0, 8.0])
            .show(ui, |ui| {
                ui.label("利用者名");
                theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut a.form.name)
                        .autocomplete("username")
                        .hint_text("ここに入力")
                        .desired_width(220.0)
                        .char_limit(paper_reader_shared::account::MAX_USER_NAME_CHARS),
                );
                ui.end_row();
                ui.label("パスワード");
                let pw = theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut a.form.password)
                        .autocomplete(if setup {
                            "new-password"
                        } else {
                            "current-password"
                        })
                        .password(true)
                        .hint_text("ここに入力")
                        .desired_width(220.0),
                );
                ui.end_row();
                if setup {
                    ui.label("もう一度");
                    theme::add_text_edit(
                        ui,
                        crate::text_field::TextField::singleline(&mut a.form.password2)
                            .autocomplete("new-password")
                            .password(true)
                            .hint_text("確認のためもう一度")
                            .desired_width(220.0),
                    );
                    ui.end_row();
                }
                if !setup && crate::text_field::submitted(ui, &pw) {
                    a.form.busy = true;
                }
            });
        if setup {
            ui.label(
                RichText::new(format!(
                    "利用者名は半角英数字と . _ -、パスワードは {} 文字以上",
                    paper_reader_shared::account::MIN_PASSWORD_CHARS
                ))
                .small()
                .color(p.weak),
            );
        }
        if let Some(e) = &a.form.error {
            ui.label(RichText::new(e).color(p.error));
        }
        ui.add_space(6.0);
        let label = if setup {
            "Webアプリのアドミンを作ってログイン"
        } else {
            "ログイン"
        };
        let pressed_enter = a.form.busy && !busy;
        let clicked = theme::primary_button(ui, label, !busy).clicked();
        if (clicked || pressed_enter) && !busy {
            if setup && a.form.password != a.form.password2 {
                a.form.busy = false;
                a.form.error = Some("確認のパスワードが一致しません".into());
                return;
            }
            a.form.busy = true;
            a.form.error = None;
            let req = LoginRequest {
                name: a.form.name.trim().to_string(),
                password: a.form.password.clone(),
            };
            drop(a);
            submit_login(acct, ui.ctx(), req, setup);
        } else if busy {
            ui.spinner();
        }
    });
}

fn submit_login(acct: &AccountRef, ctx: &egui::Context, req: LoginRequest, setup: bool) {
    let acct = acct.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = if setup {
            crate::api::setup(&req).await
        } else {
            crate::api::login(&req).await
        };
        match result {
            Ok(s) if s.user.is_some() => reload_page(),
            Ok(_) => {
                let mut a = acct.borrow_mut();
                a.form.busy = false;
                a.form.error = Some("ログインできませんでした".into());
            }
            Err(e) => {
                let mut a = acct.borrow_mut();
                a.form.busy = false;
                a.form.error = Some(e);
                a.form.password.clear();
                a.form.password2.clear();
            }
        }
        ctx.request_repaint();
    });
}

// ───────────── \u{E272} のアカウント ─────────────

/// \u{E272} の「アカウント」の欄。管理者には利用者の管理も出す。
pub fn settings_section(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette) {
    let Phase::LoggedIn(user) = acct.borrow().phase.clone() else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("\u{E4C2}").color(p.weak));
        ui.label(RichText::new(&user.name).strong().color(p.strong));
        if user.admin {
            theme::chip(ui, "Webアプリのアドミン", p.accent, p.accent_soft);
        }
        if theme::subtle_button(ui, "ログアウト").clicked() {
            wasm_bindgen_futures::spawn_local(async {
                let _ = crate::api::logout().await;
                reload_page();
            });
        }
    });
    password_form(acct, ui, p);
    // 利用者の管理は「\u{E4D6} アカウント管理」に移した（#102）
}

fn password_form(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette) {
    let mut a = acct.borrow_mut();
    let f = &mut a.password;
    let header = egui::CollapsingHeader::new("パスワードを変える")
        .id_salt("password_form")
        .open(Some(f.open))
        .show(ui, |ui| {
            egui::Grid::new("password_grid")
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    ui.label("今のパスワード");
                    theme::add_text_edit(
                        ui,
                        crate::text_field::TextField::singleline(&mut f.current)
                            .autocomplete("current-password")
                            .password(true)
                            .hint_text("ここに入力")
                            .desired_width(180.0),
                    );
                    ui.end_row();
                    ui.label("新しいパスワード");
                    theme::add_text_edit(
                        ui,
                        crate::text_field::TextField::singleline(&mut f.new)
                            .autocomplete("new-password")
                            .password(true)
                            .hint_text("ここに入力")
                            .desired_width(180.0),
                    );
                    ui.end_row();
                });
            if let Some((ok, m)) = &f.message {
                ui.label(RichText::new(m).color(if *ok { p.ok } else { p.error }));
            }
            let enabled = !f.busy && !f.current.is_empty() && !f.new.is_empty();
            theme::primary_button(ui, "変える", enabled).clicked()
        });
    if header.header_response.clicked() {
        f.open = !f.open;
    }
    if header.body_returned == Some(true) {
        f.busy = true;
        f.message = None;
        let req = ChangePasswordRequest {
            current: std::mem::take(&mut f.current),
            new: std::mem::take(&mut f.new),
        };
        drop(a);
        let acct = acct.clone();
        let ctx = ui.ctx().clone();
        wasm_bindgen_futures::spawn_local(async move {
            let r = crate::api::change_password(&req).await;
            let mut a = acct.borrow_mut();
            a.password.busy = false;
            a.password.message = Some(match r {
                Ok(_) => (
                    true,
                    "変えました（ほかの端末はログインし直しになります）".into(),
                ),
                Err(e) => (false, e),
            });
            ctx.request_repaint();
        });
    }
}

// ───────────── 利用者の管理（管理者） ─────────────

/// 利用者の一覧（読み込み済みなら）。
pub(crate) fn user_list(acct: &AccountRef) -> Vec<paper_reader_shared::account::UserListItem> {
    acct.borrow()
        .users
        .list
        .as_ref()
        .map(|l| l.users.clone())
        .unwrap_or_default()
}

/// 利用者の一覧をまだ読んでいなければ読む。
pub(crate) fn ensure_users(acct: &AccountRef, ctx: &egui::Context) {
    let need = {
        let a = acct.borrow();
        a.users.list.is_none() && !a.users.loading
    };
    if need {
        load_users(acct, ctx);
    }
}

fn load_users(acct: &AccountRef, ctx: &egui::Context) {
    acct.borrow_mut().users.loading = true;
    let acct = acct.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_users().await;
        let mut a = acct.borrow_mut();
        a.users.loading = false;
        match r {
            Ok(list) => a.users.list = Some(list),
            Err(e) => a.users.message = Some((false, e)),
        }
        ctx.request_repaint();
    });
}

enum UserAction {
    Add(NewUserRequest),
    Update(i64, UpdateUserRequest, &'static str),
    Delete(i64),
}

/// 利用者の管理の中身（#102）。`only` があればその利用者の操作だけ、`show_add` なら利用者を追加する欄を出す。
pub(crate) fn users_panel(
    acct: &AccountRef,
    ui: &mut egui::Ui,
    p: &Palette,
    me: i64,
    only: Option<i64>,
    show_add: bool,
) {
    ensure_users(acct, ui.ctx());
    if let Some(action) = users_body(acct, ui, p, me, only, show_add) {
        run_action(acct, ui.ctx(), action);
    }
}

fn users_body(
    acct: &AccountRef,
    ui: &mut egui::Ui,
    p: &Palette,
    me: i64,
    only: Option<i64>,
    show_add: bool,
) -> Option<UserAction> {
    let mut action = None;
    let mut a = acct.borrow_mut();
    let u = &mut a.users;
    if u.loading && u.list.is_none() {
        ui.spinner();
        return None;
    }
    if let Some((ok, m)) = &u.message {
        ui.label(RichText::new(m).color(if *ok { p.ok } else { p.error }));
    }
    let legacy = u.list.as_ref().is_some_and(|l| l.legacy_data);
    let users = u.list.as_ref().map(|l| l.users.clone()).unwrap_or_default();
    for user in users.iter().filter(|u| only.is_none_or(|o| o == u.id)) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&user.name).strong().color(p.strong));
            if user.admin {
                theme::chip(ui, "Webアプリのアドミン", p.accent, p.accent_soft);
            }
            if user.id == me {
                ui.label(RichText::new("（自分）").small().color(p.weak));
            }
            let toggle = if user.admin {
                "Webアプリのアドミンから外す"
            } else {
                "Webアプリのアドミンにする"
            };
            if !u.busy && ui.small_button(toggle).clicked() {
                action = Some(UserAction::Update(
                    user.id,
                    UpdateUserRequest {
                        password: None,
                        admin: Some(!user.admin),
                    },
                    "権限を変えました",
                ));
            }
            if !u.busy && ui.small_button("パスワード再設定").clicked() {
                u.reset_for = Some(user.id);
                u.reset_password.clear();
            }
            if user.id != me && !u.busy {
                if u.confirm_delete == Some(user.id) {
                    if ui
                        .small_button(
                            RichText::new("本当に消す（単語帳なども消えます）").color(p.error),
                        )
                        .clicked()
                    {
                        action = Some(UserAction::Delete(user.id));
                        u.confirm_delete = None;
                    }
                    if ui.small_button("やめる").clicked() {
                        u.confirm_delete = None;
                    }
                } else if ui.small_button("削除").clicked() {
                    u.confirm_delete = Some(user.id);
                }
            }
        });
        if u.reset_for == Some(user.id) {
            ui.horizontal(|ui| {
                ui.label("新しいパスワード");
                theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut u.reset_password)
                        .autocomplete("new-password")
                        .password(true)
                        .hint_text("ここに入力")
                        .desired_width(160.0),
                );
                if ui.button("設定").clicked() {
                    action = Some(UserAction::Update(
                        user.id,
                        UpdateUserRequest {
                            password: Some(std::mem::take(&mut u.reset_password)),
                            admin: None,
                        },
                        "パスワードを再設定しました",
                    ));
                    u.reset_for = None;
                }
                if ui.button("やめる").clicked() {
                    u.reset_for = None;
                }
            });
        }
    }
    if !show_add {
        if action.is_some() {
            u.busy = true;
            u.message = None;
        }
        return action;
    }
    ui.label(RichText::new("利用者を追加").strong().color(p.strong));
    egui::Grid::new("new_user_grid")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label("利用者名");
            theme::add_text_edit(
                ui,
                crate::text_field::TextField::singleline(&mut u.new_name)
                    .hint_text("ここに入力")
                    .desired_width(160.0),
            );
            ui.end_row();
            ui.label("パスワード");
            theme::add_text_edit(
                ui,
                crate::text_field::TextField::singleline(&mut u.new_password)
                    .autocomplete("new-password")
                    .password(true)
                    .hint_text("ここに入力")
                    .desired_width(160.0),
            );
            ui.end_row();
        });
    ui.checkbox(&mut u.new_admin, "Webアプリのアドミンにする");
    if legacy {
        ui.checkbox(
            &mut u.new_inherit,
            "これまでのデータ（単語帳・付箋・後で読む・見た論文・履歴・ランキング・知識）を引き継ぐ",
        );
    }
    let enabled = !u.busy && !u.new_name.trim().is_empty() && !u.new_password.is_empty();
    if theme::primary_button(ui, "追加する", enabled).clicked() {
        action = Some(UserAction::Add(NewUserRequest {
            name: u.new_name.trim().to_string(),
            password: std::mem::take(&mut u.new_password),
            admin: u.new_admin,
            inherit_legacy: legacy && u.new_inherit,
        }));
    }
    if action.is_some() {
        u.busy = true;
        u.message = None;
    }
    action
}

fn run_action(acct: &AccountRef, ctx: &egui::Context, action: UserAction) {
    let acct = acct.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = match action {
            UserAction::Add(req) => crate::api::add_user(&req)
                .await
                .map(|u| format!("「{}」を追加しました", u.name)),
            UserAction::Update(id, req, done) => {
                crate::api::update_user(id, &req).await.map(|_| done.into())
            }
            UserAction::Delete(id) => crate::api::delete_user(id)
                .await
                .map(|_| "削除しました".into()),
        };
        {
            let mut a = acct.borrow_mut();
            a.users.busy = false;
            match result {
                Ok(m) => {
                    a.users.message = Some((true, m));
                    a.users.new_name.clear();
                    a.users.new_admin = false;
                    a.users.new_inherit = false;
                }
                Err(e) => a.users.message = Some((false, e)),
            }
        }
        load_users(&acct, &ctx);
        ctx.request_repaint();
    });
}
