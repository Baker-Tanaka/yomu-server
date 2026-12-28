//! 右ペインの状態と、DOM のイベント・非同期処理から状態を更新する処理。

mod bookmark;
mod chat;
mod explain;
mod feedback;
mod grammar;
mod history;
mod knowledge;
mod paper;
mod read_later;
mod selection;
mod settings;
mod share;
mod words;

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use paper_reader_shared::auto_explain::{AutoExplain, LlmReadiness, should_auto_explain};
use paper_reader_shared::request::{Optimistic, RequestSeq};
use paper_reader_shared::{DictResponse, FeatureSettings, HealthResponse, Mode, WordStoreStats};
use web_sys::AbortController;

use crate::dom::{self, SelectionInfo};

pub use bookmark::{jump_to_bookmark, place_bookmark, remove_bookmark};
pub use chat::{Chat, close_chat, open_chat, send_chat, stop_chat};
pub use explain::{
    Explain, ExplainPhase, select_tag, set_explain_style, start_explain, stop_explain,
};
pub use feedback::{
    Feedback, FeedbackStage, IssueList, load_issues, preview_feedback, request_feedback,
    submit_feedback,
};
pub use grammar::{GrammarOrder, GrammarStatus, refresh_grammar};
pub use history::{
    HistoryScope, HistoryStatus, PapersStatus, delete_history_entry, delete_recent_paper,
    refresh_history, refresh_papers,
};
pub use knowledge::{
    Knowledge, KnowledgeAddPhase, add_knowledge, delete_knowledge, refresh_knowledge,
};
pub use paper::{
    PaperStatus, on_cite_action, open_by_id, open_paper, open_pdf, search, submit_input,
    trail_back, trail_jump,
};
pub use read_later::{
    ReadLater, SearchView, add_read_later, refresh_read_later, remove_read_later,
};
pub use selection::{
    DictAiPhase, DictStatus, clear_selection, fetch_dict_ai, look_up_word, on_paste, on_select,
    show_history_entry,
};
pub use settings::{FEATURES_OFF_MESSAGE, ensure_features, set_features};
pub(crate) use share::copy_to_clipboard;
pub use share::{
    ShareKind, copy_library_tree, copy_quote, copy_share_link, open_pending_share,
    open_share_target, open_shared_pdf, publish_request, show_paper_qr,
};
pub use words::{
    Ranking, Words, WordsStatus, delete_selected_words, dismiss_store_warning, edit_word,
    prune_words, refresh_ranking, refresh_words, save_word, words_more,
};

pub type SharedRef = Rc<RefCell<Shared>>;

/// 「カタカナの読みを表示する」設定の localStorage のキー
const SHOW_KANA_KEY: &str = "paper-reader.show-kana";

/// スラッシュリーディングを表示するかの設定を保存する localStorage のキー
const SHOW_SLASH_KEY: &str = "paper-reader.show-slash";

/// 自動で解説するか（AutoExplain::encode）
const AUTO_EXPLAIN_KEY: &str = "paper-reader.auto-explain";

/// 右ペインのタブ。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Explain,
    /// この論文の道具（要点・対訳・図表・請求項・質問・抄読会）
    Paper,
    Search,
    History,
    Grammar,
    Words,
}

impl Tab {
    /// 英語の機能のタブ（文法項目・単語帳）。英語をオフにしたら出さない。
    pub fn needs_english(self) -> bool {
        matches!(self, Tab::Grammar | Tab::Words)
    }
}

/// LLM の疎通状態。
#[derive(Debug, Clone, Default)]
pub enum HealthStatus {
    #[default]
    Checking,
    Ok(HealthResponse),
    Error(String),
}

/// DOM のイベントや非同期処理と共有する状態。
#[derive(Default)]
pub struct Shared {
    pub tab: Tab,
    pub paper: PaperStatus,
    /// 論文・PDF を開く要求の番号（論文と PDF で共通。追い越された要求の応答は捨てる）
    open_seq: RequestSeq,
    pub selection: Option<SelectionInfo>,
    pub dict: DictStatus,
    /// 単語の AI 訳・読みの問い合わせ
    pub dict_ai: DictAiPhase,
    dict_ai_controller: Option<AbortController>,
    /// 設定: カタカナの読み（AI の推定）を表示する
    pub show_kana: bool,
    /// 直近に引いた単語のメモ（ブラウザにだけ保存する）
    pub recent: crate::recent::RecentWords,
    /// 設定: 直近の単語のメモを表示する
    pub show_recent: bool,
    /// 設定: 英文の解説にスラッシュリーディングを付けて表示する
    pub show_slash: bool,
    /// 実験モード: 端末の LLM（WebGPU）
    pub local: crate::local_llm::LocalLlm,
    pub words: Words,
    /// 単語帳が上限に近い（確かめる画面を出す）
    pub store_warning: Option<WordStoreStats>,
    /// このページを開いている間は、上限に近い知らせをもう出さない
    store_warning_dismissed: bool,
    pub explain: Explain,
    pub health: HealthStatus,
    /// 選択を確定したら自動で解説する（既定は英文・数式だけ自動）
    pub auto_explain: AutoExplain,
    /// 選択ごとに増える番号。古い選択に対する辞書の応答を捨てるために使う
    selection_seq: RequestSeq,
    pub history: HistoryStatus,
    pub history_scope: HistoryScope,
    /// 履歴が変わったので、次に履歴タブを表示するときに読み直す
    pub history_stale: bool,
    /// 履歴の読み込みごとに増える番号（古い応答を捨てる）
    history_seq: RequestSeq,
    pub papers: PapersStatus,
    pub read_later: ReadLater,
    pub search_view: SearchView,
    /// コマンドパレットで選んだ配色（次の描画で画面に反映する）
    pub requested_theme: Option<dom::ThemeChoice>,
    /// 表示中の論文の付箋
    pub bookmark: Option<paper_reader_shared::Bookmark>,
    /// 付箋の保存の状態（失敗したときに戻す値。論文を開くたびに始めからにする）
    bookmark_edits: Optimistic<Option<paper_reader_shared::Bookmark>>,
    /// 付箋の操作の失敗・注意
    pub bookmark_error: Option<String>,
    /// 共有リンク（`/?paper=...`）で開いた。ログインしたら開く
    pub pending_share: Option<paper_reader_shared::share::ShareTarget>,
    /// PDF の共有リンク（`/?pdf=...`）で開いた。ログインしたら開く
    pub pending_pdf_share: Option<paper_reader_shared::share::PdfShareTarget>,
    /// 表示中の PDF の共有（PDF の番号, 共有キー, 論文の URL から開いたならその URL）
    pub pdf_share: Option<(i64, String, Option<String>)>,
    /// 共有リンクで開いた論文で、読み込んだら移る位置
    pub share_jump: Option<paper_reader_shared::share::SharePosition>,
    /// 共有リンクの位置が見つからなかった（解説タブの案内の上に出す）
    pub share_jump_error: Option<String>,
    /// 共有（リンクのコピー）の結果（成功か, 文言）
    pub share_message: Option<(bool, String)>,
    /// 読み進めた道すじ（#72。保存しない）
    pub trail: paper_reader_shared::trail::Trail,
    /// 見た論文の一覧を読み直す
    pub papers_stale: bool,
    /// 画面の下に数秒だけ出す知らせ（操作の失敗など）
    pub toast: Option<Toast>,
    pub grammar: GrammarStatus,
    pub grammar_order: GrammarOrder,
    /// 出現回数などが変わったので、次に文法項目タブを表示するときに読み直す
    pub grammar_stale: bool,
    pub feedback: Feedback,
    pub knowledge: Knowledge,
    pub ranking: Ranking,
    /// 機能（英語・数式・学術）のオン・オフと優先順（アカウントごとにサーバーへ保存する）。
    /// 読み込むまでは既定（すべてオン）で動く
    pub features: FeatureSettings,
    /// 機能の設定をサーバーに問い合わせたか
    features_requested: bool,
    /// 機能の設定の読み込み・保存の失敗
    pub features_error: Option<String>,
    /// 論文ライブラリ（全画面の検索・管理ページ）
    pub library: crate::library_view::LibraryState,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            show_kana: dom::load_bool(SHOW_KANA_KEY, true),
            recent: crate::recent::RecentWords::load(),
            show_recent: dom::load_bool(crate::recent::SHOW_KEY, true),
            show_slash: dom::load_bool(SHOW_SLASH_KEY, true),
            auto_explain: dom::load_string(AUTO_EXPLAIN_KEY)
                .and_then(|v| AutoExplain::decode(&v))
                .unwrap_or_default(),
            local: crate::local_llm::LocalLlm::load_settings(),
            words: Words {
                stale: true,
                prune_count: 100,
                ..Words::default()
            },
            grammar_stale: true,
            papers_stale: true,
            knowledge: Knowledge {
                stale: true,
                ..Knowledge::default()
            },
            read_later: ReadLater {
                stale: true,
                ..ReadLater::default()
            },
            ranking: Ranking {
                stale: true,
                ..Ranking::default()
            },
            ..Self::default()
        }
    }

    pub fn set_auto_explain(&mut self, value: AutoExplain) {
        self.auto_explain = value;
        dom::save_string(AUTO_EXPLAIN_KEY, &value.encode());
    }

    /// 自動で解説してよいかに関わる、LLM の状態。
    pub fn llm_readiness(&self) -> LlmReadiness {
        match &self.health {
            HealthStatus::Ok(h) if h.llm == Some(false) || h.model_available == Some(false) => {
                LlmReadiness::Unavailable
            }
            HealthStatus::Ok(h) if h.llm == Some(true) => LlmReadiness::Ready,
            _ => LlmReadiness::Unknown,
        }
    }

    /// この種類の選択で、押さなくても解説を始めるか。
    pub fn should_auto_explain(&self, mode: Mode) -> bool {
        should_auto_explain(
            self.auto_explain,
            mode,
            self.features.default_style(mode).is_some(),
            self.llm_readiness(),
        )
    }

    pub fn set_show_slash(&mut self, on: bool) {
        self.show_slash = on;
        dom::save_bool(SHOW_SLASH_KEY, on);
    }

    pub fn set_show_kana(&mut self, on: bool) {
        self.show_kana = on;
        dom::save_bool(SHOW_KANA_KEY, on);
    }

    pub fn set_show_recent(&mut self, on: bool) {
        self.show_recent = on;
        dom::save_bool(crate::recent::SHOW_KEY, on);
    }

    /// 進行中の AI 訳の問い合わせを中止する。
    fn abort_dict_ai(&mut self) {
        if let Some(c) = self.dict_ai_controller.take() {
            c.abort();
        }
        self.dict_ai = DictAiPhase::Idle;
    }

    /// 辞書の結果を反映する。単語帳が上限に近ければ知らせる。
    fn set_dict(&mut self, r: DictResponse) {
        if let Some(store) = r.store {
            if store.near_full() && !self.store_warning_dismissed {
                self.store_warning = Some(store);
            }
            if let WordsStatus::Loaded(list) = &mut self.words.status {
                list.store = store;
            }
        }
        self.words.stale = true;
        self.recent.record(&r);
        self.dict = DictStatus::Loaded(r);
    }

    /// 表示中の論文の (ID, タイトル)。
    pub fn paper_ref(&self) -> Option<(String, String)> {
        match &self.paper {
            PaperStatus::Loaded { id, title, .. } => Some((id.clone(), title.clone())),
            _ => None,
        }
    }

    /// 表示中の論文が PDF なら、その共有（PDF の番号, 共有キー, 論文の URL）。
    pub fn current_pdf_share(&self) -> Option<(i64, String, Option<String>)> {
        let PaperStatus::Loaded { id, .. } = &self.paper else {
            return None;
        };
        let pdf_id = paper_reader_shared::pdf::pdf_id_of(id)?;
        self.pdf_share.clone().filter(|(i, _, _)| *i == pdf_id)
    }

    /// 表示中の論文・PDF の鍵（タグ・メモ・区分と同じ形）。
    pub fn item_key(&self) -> Option<String> {
        let (id, _) = self.paper_ref()?;
        if paper_reader_shared::pdf::pdf_id_of(&id).is_none() {
            return Some(
                paper_reader_shared::library::arxiv_base_id(&id)
                    .unwrap_or(&id)
                    .to_string(),
            );
        }
        let (_, key, _) = self.current_pdf_share()?;
        paper_reader_shared::pdf::is_share_key(&key)
            .then(|| paper_reader_shared::mylib::pdf_tag_key(&key))
    }
}

/// サーバーと LLM の疎通を確認する。
pub fn refresh_health(this: &SharedRef, ctx: &egui::Context) {
    this.borrow_mut().health = HealthStatus::Checking;
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let status = match crate::api::fetch_health().await {
            Ok(h) => HealthStatus::Ok(h),
            Err(e) => HealthStatus::Error(e),
        };
        this.borrow_mut().health = status;
        ctx.request_repaint();
    });
}

/// タブを切り替える。切り替えた先の内容は読み直す。
pub fn show_tab(this: &SharedRef, tab: Tab) {
    let mut s = this.borrow_mut();
    // 英語の機能がオフなら、英語のタブには移らない
    let tab = if tab.needs_english() && !s.features.english {
        Tab::Explain
    } else {
        tab
    };
    s.tab = tab;
    match tab {
        Tab::Words => {
            s.words.stale = true;
            s.ranking.stale = true;
        }
        Tab::History => s.history_stale = true,
        Tab::Grammar => s.grammar_stale = true,
        // ほかの端末で積んだ分も出るように読み直す
        Tab::Search | Tab::Explain => s.read_later.stale = true,
        Tab::Paper => {}
    }
}

/// キーボードショートカット（E: 解説, Esc: 選択解除）。
pub fn on_shortcut(this: &SharedRef, ctx: &egui::Context, shortcut: dom::Shortcut) {
    match shortcut {
        dom::Shortcut::Explain => {
            let ready = {
                let mut s = this.borrow_mut();
                // 会話がある解説は E キーで作り直さない（会話が消えるため）
                let ready = s.selection.is_some()
                    && !s.explain.phase.is_running()
                    && s.explain.chat.turns.is_empty();
                if ready {
                    s.tab = Tab::Explain;
                }
                ready
            };
            if ready {
                start_explain(this, ctx, false);
            }
        }
        dom::Shortcut::ClearSelection => clear_selection(this, ctx),
    }
}

/// 画面の下に出す知らせ。
#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub error: bool,
    /// 消す時刻（最初に描いたときに決める）
    pub until: Option<f64>,
}

/// 操作の失敗などを画面の下に数秒だけ出す。
pub fn toast(this: &SharedRef, ctx: &egui::Context, text: impl Into<String>, error: bool) {
    this.borrow_mut().toast = Some(Toast {
        text: text.into(),
        error,
        until: None,
    });
    ctx.request_repaint();
}
