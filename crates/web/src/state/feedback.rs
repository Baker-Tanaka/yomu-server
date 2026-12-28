//! フィードバックと、送り先の Issue の一覧の状態と処理。

use eframe::egui;
use paper_reader_shared::issue::{IssueCreated, IssueStateFilter, IssueSummary};
use paper_reader_shared::{
    FeedbackContext, FeedbackDraft, FeedbackMeta, FeedbackPreview, FeedbackSubmit,
};

use super::{Shared, SharedRef, Tab};
use crate::dom;

/// フィードバック（不具合・要望をサーバーの DB に保存する）の段階。
#[derive(Debug, Clone, Default)]
pub enum FeedbackStage {
    /// 書いている
    #[default]
    Edit,
    /// LLM がラベルとタイトルを付けている
    Labeling,
    /// Issue にする内容を確認している
    Review(FeedbackPreview),
    /// Issue を作っている
    Sending,
    /// Issue を作った
    Done(IssueCreated),
}

/// 送り先のリポジトリの Issue の一覧（💬 の画面の下に出す）。
#[derive(Debug, Clone, Default)]
pub struct IssueList {
    pub filter: IssueStateFilter,
    pub items: Vec<IssueSummary>,
    /// 読み込んだ最後のページ（0 ならまだ読んでいない）
    pub page: u32,
    pub has_next: bool,
    /// 自分のトークンで取ったか（false なら認証なし）
    pub authenticated: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// 読み直す・絞り込みを変えるたびに進める。古い要求の応答は世代が違うので捨てる
    pub generation: u64,
}

/// フィードバックの画面の状態。
#[derive(Debug, Clone)]
pub struct Feedback {
    pub open: bool,
    pub stage: FeedbackStage,
    pub title: String,
    pub body: String,
    /// 開いている論文・選択中のテキスト・ブラウザの種類を添付する
    pub include_context: bool,
    /// 確認画面で選んでいるラベル
    pub labels: Vec<String>,
    /// AI 補完で本文の文章も整える（既定）。false ならラベルとタイトルだけ
    pub rewrite: bool,
    /// AI が整える前の、書いたままの本文（確認画面で元に戻す用）
    pub original_body: String,
    /// 確認画面で、整えた文章ではなく書いたままの文章で Issue にする
    pub use_original: bool,
    pub error: Option<String>,
    /// ラベルの定義と、Issue を作れるか
    pub meta: Option<FeedbackMeta>,
    /// 送り先の Issue の一覧
    pub issues: IssueList,
}

impl Default for Feedback {
    fn default() -> Self {
        Self {
            open: false,
            stage: FeedbackStage::Edit,
            title: String::new(),
            body: String::new(),
            include_context: true,
            labels: Vec::new(),
            rewrite: true,
            original_body: String::new(),
            use_original: false,
            error: None,
            meta: None,
            issues: IssueList::default(),
        }
    }
}

/// 報告を書き始める（浮かぶボタン・⚙・リボン・コマンドパレットから）。書きかけの内容は残す。
pub fn request_feedback(this: &SharedRef, ctx: &egui::Context) {
    if this.borrow().feedback.open {
        return;
    }
    open_feedback(this, ctx);
}

/// フィードバックの画面を開く（書きかけの内容は残す）。Issue の一覧はまだ読んでいなければ読む。
pub fn open_feedback(this: &SharedRef, ctx: &egui::Context) {
    dom::raise_sheet(dom::Sheet::Full);
    let first = {
        let mut s = this.borrow_mut();
        let f = &mut s.feedback;
        f.open = true;
        f.error = None;
        if matches!(f.stage, FeedbackStage::Done(_)) {
            f.stage = FeedbackStage::Edit;
        }
        f.issues.page == 0 && !f.issues.loading
    };
    refresh_feedback_meta(this, ctx);
    if first {
        let filter = this.borrow().feedback.issues.filter;
        load_issues(this, ctx, filter, 1);
    }
}

pub fn refresh_feedback_meta(this: &SharedRef, ctx: &egui::Context) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_feedback().await;
        let mut s = this.borrow_mut();
        match result {
            Ok(meta) => s.feedback.meta = Some(meta),
            Err(e) => log::warn!("フィードバックの設定を取得できません: {e}"),
        }
        ctx.request_repaint();
    });
}

/// Issue の一覧を読む。page が 1 なら読み直し（読み込み中でも最初から）、2 以降なら次のページを後ろに足す。
/// 読み直す・絞り込みを変えると世代を進め、それより前の要求の応答は捨てる。
pub fn load_issues(this: &SharedRef, ctx: &egui::Context, filter: IssueStateFilter, page: u32) {
    let generation = {
        let mut s = this.borrow_mut();
        let list = &mut s.feedback.issues;
        let restart = page <= 1 || list.filter != filter;
        if restart {
            *list = IssueList {
                filter,
                generation: list.generation.wrapping_add(1),
                ..IssueList::default()
            };
        } else if list.loading || page != list.page + 1 {
            // 次のページを読んでいる最中か、続きでないページ
            return;
        }
        list.loading = true;
        list.error = None;
        list.generation
    };
    let page = page.max(1);
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_issues(filter, page).await;
        {
            let mut s = this.borrow_mut();
            let list = &mut s.feedback.issues;
            if list.generation != generation {
                return;
            }
            list.loading = false;
            match result {
                Ok(r) => {
                    list.items.extend(r.items);
                    list.page = page;
                    list.has_next = r.has_next;
                    list.authenticated = r.authenticated;
                }
                Err(e) => list.error = Some(e),
            }
        }
        ctx.request_repaint();
    });
}

/// 書いたときの状況（添付する場合だけ Issue の本文に載る）。
fn feedback_context(s: &Shared) -> FeedbackContext {
    let (paper_id, paper_title) = match s.paper_ref() {
        Some((id, title)) => (Some(id), Some(title)),
        None => (None, None),
    };
    let tab = match s.tab {
        Tab::Explain => "解説",
        Tab::Paper => "この論文",
        Tab::Search => "検索",
        Tab::History => "履歴",
        Tab::Grammar => "文法項目",
        Tab::Words => "単語帳",
    };
    FeedbackContext {
        doc_key: s.item_key(),
        paper_id,
        paper_title,
        selection: s.selection.as_ref().map(|sel| sel.text.clone()),
        tab: tab.into(),
        user_agent: web_sys::window()
            .and_then(|w| w.navigator().user_agent().ok())
            .unwrap_or_default(),
    }
}

/// LLM にラベルとタイトルを付けてもらい、確認画面にする。
pub fn preview_feedback(this: &SharedRef, ctx: &egui::Context) {
    let draft = {
        let mut s = this.borrow_mut();
        let context = feedback_context(&s);
        let f = &mut s.feedback;
        if f.body.trim().is_empty() {
            f.error = Some("内容を書いてください".into());
            return;
        }
        f.error = None;
        f.stage = FeedbackStage::Labeling;
        FeedbackDraft {
            title: f.title.clone(),
            body: f.body.clone(),
            include_context: f.include_context,
            context,
            rewrite: f.rewrite,
        }
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::preview_feedback(&draft).await;
        let mut s = this.borrow_mut();
        let f = &mut s.feedback;
        if !matches!(f.stage, FeedbackStage::Labeling) {
            return;
        }
        match result {
            Ok(p) => {
                f.title = p.title.clone();
                f.labels = p.labels.clone();
                // 整えた文章を Issue にする内容にし、書いたままの文章は戻せるように残す
                f.original_body = draft.body;
                f.use_original = false;
                if p.rewritten {
                    f.body = p.body.clone();
                }
                f.stage = FeedbackStage::Review(p);
            }
            Err(e) => {
                f.error = Some(e);
                f.stage = FeedbackStage::Edit;
            }
        }
        ctx.request_repaint();
    });
}

/// 確認した内容で、設定した送り先に Issue を作る（自分のアカウントで）。作れたら Issue の一覧を読み直す。
pub fn submit_feedback(this: &SharedRef, ctx: &egui::Context) {
    let sub = {
        let mut s = this.borrow_mut();
        let context = feedback_context(&s);
        let f = &mut s.feedback;
        if matches!(f.stage, FeedbackStage::Sending) {
            return;
        }
        f.error = None;
        f.stage = FeedbackStage::Sending;
        FeedbackSubmit {
            title: f.title.clone(),
            body: f.body.clone(),
            labels: f.labels.clone(),
            include_context: f.include_context,
            context,
        }
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::submit_feedback(&sub).await;
        let created = {
            let mut s = this.borrow_mut();
            let f = &mut s.feedback;
            match result {
                Ok(created) => {
                    // Issue にできたら書いた内容は消す（失敗したら残して、直して送り直せる）
                    f.title.clear();
                    f.body.clear();
                    f.original_body.clear();
                    f.labels.clear();
                    f.stage = FeedbackStage::Done(created);
                    // DB に保存したなら、保存した Issue の一覧を読み直す（#80）
                    crate::issue_qr_view::mark_stale();
                    true
                }
                Err(e) => {
                    f.error = Some(e);
                    // 書く画面に戻す（書いた内容とラベルはそのまま）
                    f.stage = FeedbackStage::Edit;
                    false
                }
            }
        };
        if created {
            let filter = this.borrow().feedback.issues.filter;
            load_issues(&this, &ctx, filter, 1);
        }
        ctx.request_repaint();
    });
}
