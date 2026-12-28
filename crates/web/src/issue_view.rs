//! ⚙ の Issue の設定: 自分の GitHub・GitLab のアカウント（だれでも）と、Issue の送り先（管理者だけ）。
//!
//! トークンはサーバーに送って確かめ、サーバーが暗号化して保存する。画面には残さない（送ったら欄を空にする）。

use eframe::egui::{self, RichText};
use paper_reader_shared::issue::{
    IssueAccount, IssueAccountPut, IssueAccountsResponse, IssueProvider, IssueTracker,
    IssueTrackerResponse, MAX_GITLAB_URL_CHARS, MAX_ISSUE_TOKEN_CHARS, MAX_REPO_CHARS,
    normalize_gitlab_url, normalize_repo, token_create_url, validate_token,
};

use crate::account_view::AccountRef;
use crate::theme::{self, Palette};

#[derive(Default)]
pub struct IssuePanel {
    /// ⚙ のページで一度読み込んだか
    open: bool,
    loading: bool,
    busy: bool,
    tracker: Option<IssueTrackerResponse>,
    accounts: Option<IssueAccountsResponse>,
    /// 登録するトークン（サービスごと。送ったら空にする）
    github_token: String,
    gitlab_token: String,
    /// 送り先の編集（管理者）
    edit_provider: Option<IssueProvider>,
    edit_repo: String,
    edit_gitlab_url: String,
    /// このサーバーの DB に保存するか（#80）
    edit_store_db: bool,
    /// (成功したか, 文言)
    message: Option<(bool, String)>,
}

impl IssuePanel {
    fn token_mut(&mut self, provider: IssueProvider) -> &mut String {
        match provider {
            IssueProvider::Github => &mut self.github_token,
            IssueProvider::Gitlab => &mut self.gitlab_token,
        }
    }

    fn set_tracker(&mut self, t: IssueTrackerResponse) {
        self.edit_provider = t.tracker.as_ref().map(|t| t.provider);
        self.edit_repo = t
            .tracker
            .as_ref()
            .map(|t| t.repo.clone())
            .unwrap_or_default();
        self.edit_gitlab_url = t.gitlab_url.clone();
        self.edit_store_db = t.store_db;
        self.tracker = Some(t);
    }
}

enum Action {
    Register(IssueAccountPut),
    /// クリップボードのトークンを読んで登録する（トークンを作るページでコピーしたもの）
    RegisterFromClipboard(IssueProvider),
    Remove(IssueProvider),
    SaveTracker,
}

/// ⚙ の「不具合・要望」のページ（開いたままの形）。初めて出したときに読み込む。
pub fn settings_page(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette, admin: bool) {
    // 初めて出したときだけ読む（失敗しても毎回読み直さない。登録・保存のあとは run が読み直す）
    let need = {
        let mut a = acct.borrow_mut();
        !std::mem::replace(&mut a.issue.open, true)
    };
    if need {
        load(acct, ui.ctx());
    }
    ui.label(
        RichText::new("Issue のアカウント（GitHub・GitLab）")
            .strong()
            .color(p.strong),
    );
    // 読み込みに失敗したとき（送り先もアカウントも無い）は、押して読み直せるようにする
    let failed = {
        let a = acct.borrow();
        !a.issue.loading && a.issue.tracker.is_none() && a.issue.message.is_some()
    };
    if failed && theme::subtle_button(ui, "↻ 読み込み直す").clicked() {
        acct.borrow_mut().issue.message = None;
        load(acct, ui.ctx());
    }
    if let Some(action) = body(acct, ui, p, admin) {
        run(acct, ui.ctx(), action);
    }
}

fn load(acct: &AccountRef, ctx: &egui::Context) {
    acct.borrow_mut().issue.loading = true;
    let acct = acct.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let tracker = crate::api::fetch_issue_tracker().await;
        let accounts = crate::api::fetch_issue_accounts().await;
        let mut a = acct.borrow_mut();
        let panel = &mut a.issue;
        panel.loading = false;
        match (tracker, accounts) {
            (Ok(t), Ok(list)) => {
                panel.set_tracker(t);
                panel.accounts = Some(list);
            }
            (Err(e), _) | (_, Err(e)) => panel.message = Some((false, e)),
        }
        ctx.request_repaint();
    });
}

fn body(acct: &AccountRef, ui: &mut egui::Ui, p: &Palette, admin: bool) -> Option<Action> {
    let mut a = acct.borrow_mut();
    let panel = &mut a.issue;
    if panel.loading || panel.tracker.is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("読み込み中…").color(p.weak));
        });
        message(ui, p, panel);
        return None;
    }
    let mut action = None;
    tracker_summary(ui, p, panel);
    ui.add_space(4.0);
    for provider in IssueProvider::ALL {
        if let Some(a) = account_row(ui, p, panel, provider) {
            action = Some(a);
        }
        ui.add_space(4.0);
    }
    if admin {
        ui.separator();
        if let Some(a) = tracker_form(ui, p, panel) {
            action = Some(a);
        }
    }
    message(ui, p, panel);
    action
}

fn message(ui: &mut egui::Ui, p: &Palette, panel: &IssuePanel) {
    if let Some((ok, m)) = &panel.message {
        ui.label(RichText::new(m).color(if *ok { p.ok } else { p.error }));
    }
}

fn tracker_summary(ui: &mut egui::Ui, p: &Palette, panel: &IssuePanel) {
    let tracker = panel.tracker.as_ref().and_then(|t| t.tracker.as_ref());
    let text = match tracker {
        Some(t) => format!(
            "Issue の送り先: {}（{}）。不具合・要望の一覧の「Issue にする」で、ここに登録した自分の {} のアカウントで作ります",
            t.repo_url(),
            t.provider.label(),
            t.provider.label()
        ),
        None => "Issue の送り先はまだ設定されていません（Webアプリのアドミンが設定します）".into(),
    };
    ui.label(
        RichText::new(text)
            .size(crate::theme::caption())
            .color(p.weak),
    );
}

/// 登録したアカウントが、今の送り先で使えるか（GitLab はサーバーが同じか）。
fn usable(account: &IssueAccount, tracker: Option<&IssueTracker>, gitlab_url: &str) -> bool {
    match account.provider {
        IssueProvider::Github => true,
        IssueProvider::Gitlab => {
            account.host_url == tracker.map_or(gitlab_url, |t| t.gitlab_url.as_str())
        }
    }
}

fn account_row(
    ui: &mut egui::Ui,
    p: &Palette,
    panel: &mut IssuePanel,
    provider: IssueProvider,
) -> Option<Action> {
    let t = panel.tracker.as_ref()?;
    let (tracker, gitlab_url) = (t.tracker.clone(), t.gitlab_url.clone());
    let accounts = panel.accounts.clone().unwrap_or_default();
    let account = accounts.accounts.iter().find(|a| a.provider == provider);
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(provider.label()).strong().color(p.strong));
        if tracker.as_ref().is_some_and(|t| t.provider == provider) {
            theme::chip(ui, "送り先", p.accent, p.accent_soft);
        }
        match account {
            Some(acc) => {
                ui.label(RichText::new(format!("@{}", acc.login)).color(p.text));
                if provider == IssueProvider::Gitlab {
                    ui.label(
                        RichText::new(&acc.host_url)
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                }
                if !usable(acc, tracker.as_ref(), &gitlab_url) {
                    ui.label(
                        RichText::new(
                            "送り先の GitLab のサーバーが変わったため、登録し直してください",
                        )
                        .size(crate::theme::caption())
                        .color(p.error),
                    );
                }
                if theme::confirm_delete_button(
                    ui,
                    ("issue_account", provider.as_str()),
                    "登録を削除",
                    "サーバーからこのアカウントのトークンを削除します",
                    !panel.busy,
                ) {
                    action = Some(Action::Remove(provider));
                }
            }
            None => {
                ui.label(
                    RichText::new("未登録")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
        }
    });
    if !accounts.can_register {
        ui.label(
            RichText::new(
                "サーバーに ISSUE_TOKEN_KEY が無いため登録できません（Webアプリのアドミンに伝えてください）",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
        return action;
    }
    ui.label(
        RichText::new(token_help(provider, &gitlab_url))
            .size(crate::theme::caption())
            .color(p.weak),
    );
    let busy = panel.busy;
    // ① 必要な権限を埋めた作成ページを開く → ② コピーしたトークンをそのまま登録する
    ui.horizontal_wrapped(|ui| {
        let url = token_create_url(provider, &gitlab_url, tracker.as_ref());
        if theme::subtle_button(ui, &format!("① {} でトークンを作る ↗", provider.label()))
            .on_hover_text("名前・権限を入れた作成ページを新しいタブで開きます。作ったトークンをコピーして戻ってください")
            .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        if theme::primary_button(ui, "② \u{E198} クリップボードから登録", !busy)
            .on_hover_text("コピーしたトークンを読み取って、そのまま登録します（画面には出しません）")
            .clicked()
        {
            action = Some(Action::RegisterFromClipboard(provider));
        }
    });
    ui.label(
        RichText::new("または、トークンを貼って登録:")
            .size(crate::theme::caption())
            .color(p.weak),
    );
    ui.horizontal(|ui| {
        let token = panel.token_mut(provider);
        theme::add_text_edit(
            ui,
            crate::text_field::TextField::singleline(token)
                .id_salt(provider.as_str())
                .password(true)
                .hint_text("トークン")
                .char_limit(MAX_ISSUE_TOKEN_CHARS)
                .desired_width(200.0),
        );
        let label = if account.is_some() {
            "登録し直す"
        } else {
            "登録"
        };
        if theme::primary_button(ui, label, !busy && !token.trim().is_empty()).clicked() {
            action = Some(Action::Register(IssueAccountPut {
                provider,
                token: std::mem::take(token),
            }));
        }
    });
    action
}

/// どんなトークンを作ればよいか。
fn token_help(provider: IssueProvider, gitlab_url: &str) -> String {
    match provider {
        IssueProvider::Github => {
            "① で開くページは、Issue の読み書き（Issues: Read and write）と期限 90 日を入れてあります。\
             リポジトリの範囲（Repository access）で送り先のリポジトリだけを選び、\
             トークンを作るボタン（Generate token）を押して、出たトークンをコピーして ② を押してください"
                .into()
        }
        IssueProvider::Gitlab => format!(
            "① で開く {gitlab_url} のページは、api の権限（api スコープ）を入れてあります\
             （送り先のプロジェクトで報告者（Reporter）以上の役割が要ります）。\
             トークンを作るボタン（Create token）を押し、出たトークンをコピーして ② を押してください"
        ),
    }
}

/// 送り先の設定（管理者）。
fn tracker_form(ui: &mut egui::Ui, p: &Palette, panel: &mut IssuePanel) -> Option<Action> {
    ui.label(
        RichText::new("Issue の送り先（Webアプリのアドミン）")
            .strong()
            .color(p.strong),
    );
    ui.horizontal_wrapped(|ui| {
        theme::segmented(
            ui,
            &mut panel.edit_provider,
            &[
                (None, "使わない"),
                (Some(IssueProvider::Github), "GitHub"),
                (Some(IssueProvider::Gitlab), "GitLab"),
            ],
        );
    });
    egui::Grid::new("issue_tracker_grid")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            if panel.edit_provider == Some(IssueProvider::Gitlab) {
                ui.label("GitLab の URL");
                theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut panel.edit_gitlab_url)
                        .hint_text("https://gitlab.com")
                        .char_limit(MAX_GITLAB_URL_CHARS)
                        .desired_width(220.0),
                );
                ui.end_row();
            }
            if panel.edit_provider.is_some() {
                ui.label("リポジトリ");
                theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut panel.edit_repo)
                        .hint_text(match panel.edit_provider {
                            Some(IssueProvider::Gitlab) => "group/project",
                            _ => "owner/name",
                        })
                        .char_limit(MAX_REPO_CHARS)
                        .desired_width(220.0),
                );
                ui.end_row();
            }
        });
    ui.checkbox(
        &mut panel.edit_store_db,
        "Issue をこのサーバーの DB に保存する（送り先には送らない）",
    )
    .on_hover_text(
        "保存した Issue は \u{E16C} の一覧で見られ、「\u{EAF0} QR で書き出す」で別の Yomu サーバーへ運んで、そこから GitHub・GitLab に送れます",
    );
    let problem = tracker_problem(panel);
    if let Some(e) = &problem {
        ui.label(RichText::new(e).size(crate::theme::caption()).color(p.weak));
    }
    let changed = panel.tracker.as_ref().is_some_and(|t| {
        t.tracker.as_ref().map(|t| t.provider) != panel.edit_provider
            || t.tracker.as_ref().map(|t| t.repo.as_str()).unwrap_or("") != panel.edit_repo.trim()
            || (panel.edit_provider == Some(IssueProvider::Gitlab)
                && t.gitlab_url != panel.edit_gitlab_url.trim())
            || t.store_db != panel.edit_store_db
    });
    let enabled = !panel.busy && changed && problem.is_none();
    theme::primary_button(ui, "送り先を保存", enabled)
        .clicked()
        .then_some(Action::SaveTracker)
}

/// 送り先の入力の誤り（サーバーと同じ確かめ方）。
fn tracker_problem(panel: &IssuePanel) -> Option<String> {
    let provider = panel.edit_provider?;
    if provider == IssueProvider::Gitlab
        && let Err(e) = normalize_gitlab_url(&panel.edit_gitlab_url)
    {
        return Some(e);
    }
    normalize_repo(provider, &panel.edit_repo).err()
}

fn run(acct: &AccountRef, ctx: &egui::Context, action: Action) {
    let put = {
        let mut a = acct.borrow_mut();
        a.issue.busy = true;
        a.issue.message = None;
        crate::api::IssueTrackerPut {
            provider: a.issue.edit_provider,
            repo: a.issue.edit_repo.trim().to_string(),
            gitlab_url: a.issue.edit_gitlab_url.trim().to_string(),
            store_db: Some(a.issue.edit_store_db),
        }
    };
    let acct = acct.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = match action {
            Action::Register(req) => crate::api::put_issue_account(&req)
                .await
                .map(|list| Outcome::Accounts(list, "登録しました")),
            Action::RegisterFromClipboard(provider) => match read_clipboard().await {
                Ok(token) => crate::api::put_issue_account(&IssueAccountPut { provider, token })
                    .await
                    .map(|list| Outcome::Accounts(list, "登録しました")),
                Err(e) => Err(e),
            },
            Action::Remove(provider) => crate::api::delete_issue_account(provider)
                .await
                .map(|list| Outcome::Accounts(list, "登録を削除しました")),
            Action::SaveTracker => crate::api::put_issue_tracker(&put)
                .await
                .map(Outcome::Tracker),
        };
        let mut a = acct.borrow_mut();
        let panel = &mut a.issue;
        panel.busy = false;
        match result {
            Ok(Outcome::Accounts(list, msg)) => {
                panel.accounts = Some(list);
                panel.message = Some((true, msg.into()));
            }
            Ok(Outcome::Tracker(t)) => {
                panel.set_tracker(t);
                panel.message = Some((true, "送り先を保存しました".into()));
            }
            Err(e) => panel.message = Some((false, e)),
        }
        ctx.request_repaint();
    });
}

/// クリップボードの文字を読む（トークン）。読めない・空・トークンの形でなければ、その理由を返す。
async fn read_clipboard() -> Result<String, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let text = wasm_bindgen_futures::JsFuture::from(window.navigator().clipboard().read_text())
        .await
        .map_err(|_| {
            "クリップボードを読めません（ブラウザが許可しませんでした）。トークンを欄に貼って登録してください"
                .to_string()
        })?
        .as_string()
        .unwrap_or_default();
    validate_token(&text).map(str::to_string).map_err(|e| {
        format!(
            "クリップボードの中身がトークンではありません（{e}）。トークンをコピーし直してください"
        )
    })
}

enum Outcome {
    Accounts(IssueAccountsResponse, &'static str),
    Tracker(IssueTrackerResponse),
}
