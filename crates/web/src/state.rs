//! 右ペインの状態と、DOM のイベント・非同期処理から状態を更新する処理。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use paper_reader_shared::auto_explain::{AutoExplain, LlmReadiness, should_auto_explain};
use paper_reader_shared::issue::{IssueCreated, IssueStateFilter, IssueSummary};
use paper_reader_shared::request::{Load, Optimistic, RequestSeq, Ticket};
use paper_reader_shared::{
    ChatMessage, ChatRequest, ChatRole, DictResponse, ExplainRequest, ExplainStyle, ExplainTag,
    FeatureSettings, FeedbackContext, FeedbackDraft, FeedbackMeta, FeedbackPreview, FeedbackSubmit,
    GrammarTagsResponse, HealthResponse, HistoryEntry, HistoryRecord, KnowledgeAdd,
    KnowledgeListResponse, KnowledgeRef, MAX_CHAT_ANSWER_CHARS, MAX_CHAT_QUESTION_CHARS,
    MAX_CONTEXT_CHARS, MAX_TEXT_CHARS, Mode, ReadLaterItem, WebSource, WordListResponse, WordNote,
    WordSort, WordStoreStats, WordUpsert, clip_context, paper_url_from_input, recent_chat_messages,
    sse_event,
};
use web_sys::AbortController;

use crate::dom::{self, SelectionInfo};

pub type SharedRef = Rc<RefCell<Shared>>;

/// 論文の読み込み状態。
#[derive(Debug, Clone, Default)]
pub enum PaperStatus {
    #[default]
    Empty,
    Loading,
    Loaded {
        id: String,
        title: String,
        source_url: String,
    },
    Error(String),
}

/// 辞書の検索状態。
#[derive(Debug, Clone, Default)]
pub enum DictStatus {
    /// 単語が選択されていない
    #[default]
    Idle,
    Loading,
    Loaded(DictResponse),
    Error(String),
}

/// 単語の AI 訳・カタカナの読みの問い合わせ状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DictAiPhase {
    #[default]
    Idle,
    Loading,
    Error(String),
}

/// 単語帳の一覧の状態。
pub type WordsStatus = Load<WordListResponse>;

/// 単語帳タブの状態。
#[derive(Debug, Clone, Default)]
pub struct Words {
    pub status: WordsStatus,
    /// 次に単語帳タブを表示するときに読み直す
    pub stale: bool,
    /// 見出しの前方一致で絞り込む
    pub query: String,
    pub sort: WordSort,
    /// 削除するために選んだ語
    pub selected: std::collections::BTreeSet<String>,
    /// 追加・編集の入力欄
    pub form_open: bool,
    pub form_word: String,
    pub form_kana: String,
    pub form_meanings: String,
    /// 操作の結果（成功なら true）
    pub message: Option<(bool, String)>,
    pub busy: bool,
    /// 続きを読み込み中
    pub loading_more: bool,
    /// 「検索回数の少ない語を削除」の語数
    pub prune_count: i64,
    seq: u64,
}

/// 解説の進み具合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ExplainPhase {
    #[default]
    Idle,
    /// サーバーへ接続中、または最初の文字を待っている
    Connecting,
    /// 他の解説の生成待ち
    Queued,
    Streaming,
    Done,
    Error(String),
}

impl ExplainPhase {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Connecting | Self::Queued | Self::Streaming)
    }
}

/// 解説のあとのチャット（続けて質問する）。対象の解説と一緒に消え、保存はしない。
#[derive(Default)]
pub struct Chat {
    pub open: bool,
    /// 質問と回答が交互。回答待ち・失敗のあいだは最後が質問
    pub turns: Vec<ChatMessage>,
    /// 生成中の回答（失敗したときは受信できた分）
    pub answer: String,
    pub phase: ExplainPhase,
    /// 次の描画で最後の質問が上に来るようにスクロールする（質問がまだ無ければチャットを見せる）
    pub scroll_to_question: bool,
    /// 次の描画で質問欄にフォーカスを移す
    pub focus_input: bool,
    /// 質問欄に戻す文字（回答が届く前に止めた質問）
    pub restore_input: Option<String>,
    /// 質問の前に Web 検索する（切り替えは別の対象を選んでも残す）
    pub web_search: bool,
    /// 生成中の回答のための Web 検索の出典
    pub pending_sources: Vec<WebSource>,
    /// 回答（turns の番号）ごとの Web 検索の出典
    pub sources: Vec<(usize, Vec<WebSource>)>,
    /// 質問ごとに増える番号（中止した回答の遅れて届いたイベントを捨てる）
    seq: u64,
    controller: Option<AbortController>,
}

impl Chat {
    fn abort(&mut self) {
        if let Some(c) = self.controller.take() {
            c.abort();
        }
        self.seq += 1;
    }

    fn reset(&mut self) {
        self.abort();
        *self = Self {
            seq: self.seq,
            web_search: self.web_search,
            ..Self::default()
        };
    }

    /// 回答を確定する。
    fn finish(&mut self) {
        self.controller = None;
        if self.answer.trim().is_empty() {
            self.phase = ExplainPhase::Error("回答が空でした".into());
            return;
        }
        if !self.pending_sources.is_empty() {
            self.sources
                .push((self.turns.len(), std::mem::take(&mut self.pending_sources)));
        }
        self.turns.push(ChatMessage {
            role: ChatRole::Assistant,
            content: std::mem::take(&mut self.answer),
        });
        self.phase = ExplainPhase::Idle;
    }
}

#[derive(Default)]
pub struct Explain {
    pub phase: ExplainPhase,
    /// 受信済みの Markdown
    pub markdown: String,
    /// 解説の対象（表示用）
    pub target: Option<(Mode, String)>,
    /// 解説の種類。新しく選択したら対象に合わせた解説（英語・数式）に戻る
    pub style: ExplainStyle,
    /// サーバーのキャッシュから返された解説か
    pub from_cache: bool,
    /// 英文で検出した文法項目（tags イベント）
    pub tags: Vec<ExplainTag>,
    /// tags イベントを受け取ったか（英文のとき、受け取るまでは「判定中」）
    pub tags_received: bool,
    /// クリックで詳しく表示している文法項目
    pub selected_tag: Option<usize>,
    /// 選んだ文法項目を本文で見つけてハイライトできたか
    pub highlight_found: bool,
    /// 解説に添えた知識（knowledge イベント）
    pub knowledge: Vec<KnowledgeRef>,
    /// この解説を知識に登録する操作の状態
    pub knowledge_add: KnowledgeAddPhase,
    pub chat: Chat,
    /// 解説ごとに増える番号。中止した解説から遅れて届いたイベントを捨てる
    seq: u64,
    controller: Option<AbortController>,
}

impl Explain {
    /// 進行中の解説を中止する。
    fn abort(&mut self) {
        if let Some(c) = self.controller.take() {
            c.abort();
        }
        self.seq += 1;
    }

    /// 中止して表示も空にする。
    fn reset(&mut self) {
        self.abort();
        self.phase = ExplainPhase::Idle;
        self.markdown.clear();
        self.target = None;
        self.style = ExplainStyle::Standard;
        self.from_cache = false;
        self.clear_tags();
        self.knowledge.clear();
        self.knowledge_add = KnowledgeAddPhase::Idle;
        self.chat.reset();
    }

    fn clear_tags(&mut self) {
        self.tags.clear();
        self.tags_received = false;
        self.selected_tag = None;
        self.highlight_found = false;
        dom::clear_highlight();
    }
}

/// 解説を知識に登録する操作の状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum KnowledgeAddPhase {
    #[default]
    Idle,
    Adding,
    /// 登録した用語
    Added(String),
    Error(String),
}

/// 知識（RAG）の一覧（設定画面）。
#[derive(Default)]
pub struct Knowledge {
    pub list: Option<KnowledgeListResponse>,
    pub loading: bool,
    pub error: Option<String>,
    /// 次に設定画面を開いたときに読み直す
    pub stale: bool,
}

/// 学習ランキング（単語帳タブの上）。
#[derive(Default)]
pub struct Ranking {
    pub data: Option<paper_reader_shared::RankingResponse>,
    pub loading: bool,
    pub error: Option<String>,
    /// 次に単語帳タブを表示するときに読み直す
    pub stale: bool,
    /// リセットの確認を出している
    pub confirm_reset: bool,
}

/// 文法項目タブのデータの状態。
pub type GrammarStatus = Load<GrammarTagsResponse>;

/// 文法項目タブの並び順。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GrammarOrder {
    #[default]
    Category,
    Frequency,
}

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

/// 「カタカナの読みを表示する」設定の localStorage のキー
const SHOW_KANA_KEY: &str = "paper-reader.show-kana";
/// スラッシュリーディングを表示するかの設定を保存する localStorage のキー
const SHOW_SLASH_KEY: &str = "paper-reader.show-slash";
/// 自動で解説するか（AutoExplain::encode）
const AUTO_EXPLAIN_KEY: &str = "paper-reader.auto-explain";

/// 履歴の読み込み状態。
pub type HistoryStatus = Load<Vec<HistoryEntry>>;

/// 右ペインのタブ。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Explain,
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

/// 履歴タブで表示する範囲。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HistoryScope {
    /// 見た論文の一覧
    #[default]
    Papers,
    /// 表示中の論文の単語・英文
    ThisPaper,
    /// すべての論文の単語・英文
    AllPapers,
}

/// 見た論文の一覧の状態。
pub type PapersStatus = Load<paper_reader_shared::RecentPapersResponse>;

/// 「論文」タブ（もとの検索タブ）の中の切り替え。キーワードの検索は論文ライブラリだけにした（#87）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchView {
    /// 後で読む論文
    #[default]
    Later,
    /// アップロードした PDF
    Pdf,
}

/// 後で読む論文。保存の正はサーバーで、操作は先に画面へ反映してから読み直して合わせる。
#[derive(Debug, Clone, Default)]
pub struct ReadLater {
    /// 後から積んだ順
    pub items: Vec<ReadLaterItem>,
    /// 一度でも読み込めた
    pub loaded: bool,
    loading: bool,
    /// 次に表示するときに読み直す
    pub stale: bool,
    /// 操作ごとに増える番号（操作の前に始めた読み込みの結果を捨てる）
    seq: u64,
    /// 読み込みの失敗
    pub load_error: Option<String>,
    /// 追加・削除の失敗
    pub error: Option<String>,
}

impl ReadLater {
    pub fn contains(&self, id: &str) -> bool {
        self.items.iter().any(|i| i.id == id)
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
}

/// 本文での新しい選択を反映する。単語なら辞書を引いて履歴に残し、自動解説が有効なら解説も始める。
/// 英語・数式・学術のうちオフの機能は、選択しても動かさない（英語がオフなら辞書も引かない）。
pub fn on_select(this: &SharedRef, ctx: &egui::Context, info: SelectionInfo) {
    let english = this.borrow().features.english;
    if info.mode == Mode::Word && english {
        record_history(this, ctx, &info, Vec::new());
    }
    let auto = {
        let mut s = this.borrow_mut();
        s.tab = Tab::Explain;
        s.should_auto_explain(info.mode)
    };
    crate::selection_menu::show_explain(!auto);
    // スマホでは選んでいる間はシートを上げない（つまみで範囲を調整している本文が隠れるため）。
    // 開いていたら「少し」に下げ、上の小さな表示（単語は和訳、英文は「解説する」）にする
    if dom::is_mobile() && dom::sheet() > dom::Sheet::Peek {
        dom::set_sheet(dom::Sheet::Peek);
    }
    apply_selection(this, ctx, info, false);
    if auto {
        // 自動の解説も、シートは下げたまま始める（「見る」で開く）
        begin_explain(this, ctx, false);
    }
}

/// 履歴の項目を再表示する。解説がキャッシュにあればそれも表示する（LLM は呼ばれない）。
pub fn show_history_entry(this: &SharedRef, ctx: &egui::Context, entry: &HistoryEntry) {
    dom::clear_selection();
    let info = SelectionInfo {
        text: entry.text.clone(),
        context: entry.context.clone(),
        mode: entry.mode,
    };
    this.borrow_mut().tab = Tab::Explain;
    apply_selection(this, ctx, info, false);
    // 保存済みの解説は英語・数式の解説なので、その機能がオンのときだけ出す（LLM は呼ばれない）
    let show_cached = {
        let mut s = this.borrow_mut();
        let ok = entry.has_explanation && s.features.allows(entry.mode, ExplainStyle::Standard);
        if ok {
            s.explain.style = ExplainStyle::Standard;
        }
        ok
    };
    if show_cached {
        start_explain(this, ctx, false);
    }
}

/// 直近の単語のメモから、その語をもう一度引く（本文の選択は外す）。
pub fn look_up_word(this: &SharedRef, ctx: &egui::Context, word: &str) {
    dom::clear_selection();
    let info = SelectionInfo {
        text: word.to_string(),
        context: word.to_string(),
        mode: Mode::Word,
    };
    this.borrow_mut().tab = Tab::Explain;
    apply_selection(this, ctx, info, false);
}

/// 入力欄の外でキーボードから貼り付けた文字列。論文の URL・ID なら開き、
/// それ以外は本文で選んだときと同じく辞書を引く・解説する（本文の選択は外し、解説タブを出す）。
pub fn on_paste(this: &SharedRef, ctx: &egui::Context, raw: &str) {
    let Some(pasted) = paper_reader_shared::classify_paste(raw) else {
        return;
    };
    let (text, mode) = match pasted {
        paper_reader_shared::Pasted::Open(url) => {
            open_paper(this, ctx, url);
            return;
        }
        paper_reader_shared::Pasted::Text { text, mode } => (text, mode),
    };
    dom::clear_selection();
    let info = SelectionInfo {
        context: text.clone(),
        text,
        mode,
    };
    let (english, auto) = {
        let mut s = this.borrow_mut();
        s.tab = Tab::Explain;
        (s.features.english, s.should_auto_explain(mode))
    };
    if mode == Mode::Word && english {
        record_history(this, ctx, &info, Vec::new());
    }
    // 貼り付けは本文を見ながらの操作ではないので、スマホでは結果が見えるようシートを上げる
    if dom::is_mobile() && dom::sheet() == dom::Sheet::Peek {
        dom::set_sheet(dom::Sheet::Half);
    }
    apply_selection(this, ctx, info, auto);
}

/// 選択を解除する（本文の選択と右ペインの表示の両方）。
pub fn clear_selection(this: &SharedRef, ctx: &egui::Context) {
    dom::clear_selection();
    let mut s = this.borrow_mut();
    s.selection_seq.issue();
    s.selection = None;
    s.dict = DictStatus::Idle;
    s.abort_dict_ai();
    s.explain.reset();
    ctx.request_repaint();
}

fn apply_selection(this: &SharedRef, ctx: &egui::Context, info: SelectionInfo, explain: bool) {
    let (seq, word) = {
        let mut s = this.borrow_mut();
        let seq = s.selection_seq.issue();
        // 新しい選択が来たら進行中の解説と AI 訳は中止する
        s.explain.reset();
        // 最初に出す解説の種類は、機能の優先順で決める（使える機能が無ければ解説しない）
        s.explain.style = s
            .features
            .default_style(info.mode)
            .unwrap_or(ExplainStyle::Standard);
        s.abort_dict_ai();
        let word = (info.mode == Mode::Word && s.features.english).then(|| info.text.clone());
        s.dict = if word.is_some() {
            DictStatus::Loading
        } else {
            DictStatus::Idle
        };
        s.selection = Some(info);
        (seq, word)
    };
    if explain {
        start_explain(this, ctx, false);
    }
    ctx.request_repaint();

    let Some(word) = word else {
        return;
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_dict(&word).await;
        let wants_ai = {
            let mut s = this.borrow_mut();
            // 応答待ちの間に別の選択が来ていたら、この結果は捨てる
            if !s.selection_seq.is_latest(seq) {
                return;
            }
            let wants_ai = match result {
                Ok(r) => {
                    let wants = r.wants_ai(s.show_kana);
                    s.set_dict(r);
                    wants
                }
                Err(e) => {
                    s.dict = DictStatus::Error(e);
                    false
                }
            };
            ctx.request_repaint();
            wants_ai
        };
        if wants_ai {
            fetch_dict_ai(&this, &ctx);
        }
    });
}

/// 辞書に無い語の訳と、カタカナの読みを AI に頼む（結果は単語帳に保存され、辞書の表示に足す）。
pub fn fetch_dict_ai(this: &SharedRef, ctx: &egui::Context) {
    let (req, seq, signal) = {
        let mut s = this.borrow_mut();
        let Some(sel) = s.selection.clone() else {
            return;
        };
        if sel.mode != Mode::Word || !s.features.english {
            return;
        }
        s.abort_dict_ai();
        let Ok(controller) = AbortController::new() else {
            return;
        };
        let signal = controller.signal();
        s.dict_ai_controller = Some(controller);
        s.dict_ai = DictAiPhase::Loading;
        let req = paper_reader_shared::DictAiRequest {
            word: sel.text.clone(),
            context: clip_context(&sel.context, &sel.text, 600),
        };
        (req, s.selection_seq.latest(), signal)
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_dict_ai(&req, &signal).await;
        let mut s = this.borrow_mut();
        if !s.selection_seq.is_latest(seq) || signal.aborted() {
            return;
        }
        s.dict_ai_controller = None;
        match result {
            Ok(r) => {
                s.dict_ai = DictAiPhase::Idle;
                s.set_dict(r);
            }
            Err(e) => s.dict_ai = DictAiPhase::Error(e),
        }
        ctx.request_repaint();
    });
}

/// 単語帳が上限に近い知らせを閉じる（このページを開いている間は出さない）。
pub fn dismiss_store_warning(this: &SharedRef) {
    let mut s = this.borrow_mut();
    s.store_warning = None;
    s.store_warning_dismissed = true;
}

// ───────────── 単語帳 ─────────────

/// 単語帳を読み込む（1 ページ目から）。
pub fn refresh_words(this: &SharedRef, ctx: &egui::Context) {
    let (seq, q, sort) = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        w.stale = false;
        w.seq += 1;
        w.loading_more = false;
        if !matches!(w.status, WordsStatus::Loaded(_)) {
            w.status = WordsStatus::Loading;
        }
        (w.seq, w.query.trim().to_string(), w.sort)
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_words(&q, sort, 0).await;
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.seq != seq {
            return;
        }
        w.status = match result {
            Ok(r) => {
                // 一覧から消えた語は選択からも外す
                w.selected
                    .retain(|word| r.items.iter().any(|i| &i.word == word));
                WordsStatus::Loaded(r)
            }
            Err(e) => WordsStatus::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 単語帳の続きを読み込む。
pub fn words_more(this: &SharedRef, ctx: &egui::Context) {
    let (seq, q, sort, offset) = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        let WordsStatus::Loaded(list) = &w.status else {
            return;
        };
        if w.loading_more || list.items.len() as i64 >= list.total {
            return;
        }
        let offset = list.items.len() as i64;
        w.loading_more = true;
        (w.seq, w.query.trim().to_string(), w.sort, offset)
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_words(&q, sort, offset).await;
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.seq != seq {
            return;
        }
        w.loading_more = false;
        match (result, &mut w.status) {
            (Ok(r), WordsStatus::Loaded(list)) => {
                for item in r.items {
                    if !list.items.iter().any(|i| i.word == item.word) {
                        list.items.push(item);
                    }
                }
                list.total = r.total;
                list.store = r.store;
            }
            (Err(e), _) => w.message = Some((false, e)),
            _ => {}
        }
        ctx.request_repaint();
    });
}

/// 単語帳の語を入力欄に入れて編集する。
pub fn edit_word(this: &SharedRef, note: &WordNote) {
    let mut s = this.borrow_mut();
    let w = &mut s.words;
    w.form_open = true;
    w.form_word = note.word.clone();
    w.form_kana = note.kana.clone().unwrap_or_default();
    w.form_meanings = note.meanings.join("\n");
    w.message = None;
}

/// 入力欄の語を登録する（自分で登録した語は自動では消えない）。
pub fn save_word(this: &SharedRef, ctx: &egui::Context) {
    let upsert = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.busy {
            return;
        }
        w.busy = true;
        w.message = None;
        WordUpsert {
            word: w.form_word.clone(),
            kana: w.form_kana.clone(),
            meanings: w.form_meanings.clone(),
        }
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::save_word(&upsert).await;
        {
            let mut s = this.borrow_mut();
            let w = &mut s.words;
            w.busy = false;
            match result {
                Ok(note) => {
                    w.message = Some((true, format!("「{}」を登録しました", note.word)));
                    w.form_word.clear();
                    w.form_kana.clear();
                    w.form_meanings.clear();
                    w.form_open = false;
                    w.stale = true;
                    let word = note.word.clone();
                    update_shown_note(&mut s, &word, Some(note));
                }
                Err(e) => w.message = Some((false, e)),
            }
        }
        ctx.request_repaint();
    });
}

/// 選んだ語を単語帳から削除する。
pub fn delete_selected_words(this: &SharedRef, ctx: &egui::Context) {
    let words: Vec<String> = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.busy || w.selected.is_empty() {
            return;
        }
        w.busy = true;
        w.message = None;
        w.selected.iter().cloned().collect()
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_words(words.clone()).await;
        if result.is_ok() {
            let mut s = this.borrow_mut();
            for w in &words {
                update_shown_note(&mut s, w, None);
            }
        }
        after_delete(&this, &ctx, result);
    });
}

/// 検索回数の少ない語から `count` 語を削除する（自分で登録した語は残す）。
pub fn prune_words(this: &SharedRef, ctx: &egui::Context, count: i64) {
    {
        let mut s = this.borrow_mut();
        if s.words.busy {
            return;
        }
        s.words.busy = true;
        s.words.message = None;
        s.store_warning = None;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::prune_words(count).await;
        after_delete(&this, &ctx, result);
    });
}

fn after_delete(
    this: &SharedRef,
    ctx: &egui::Context,
    result: Result<paper_reader_shared::WordDeleteResult, String>,
) {
    {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        w.busy = false;
        match result {
            Ok(r) => {
                w.selected.clear();
                w.message = Some((true, format!("{} 語を削除しました", r.deleted)));
                if let WordsStatus::Loaded(list) = &mut w.status {
                    list.store = r.store;
                }
                w.stale = true;
            }
            Err(e) => w.message = Some((false, e)),
        }
    }
    ctx.request_repaint();
}

/// 単語帳を変えたら、表示中の辞書の結果にも反映する（`note` が None なら消した）。
fn update_shown_note(s: &mut Shared, word: &str, note: Option<WordNote>) {
    if let DictStatus::Loaded(r) = &mut s.dict
        && r.note_word() == word
    {
        r.note = note;
    }
}

/// 現在の選択の解説を始める（進行中のものがあれば中止してから）。
/// `regenerate` が true ならキャッシュを使わずに生成し直す。
pub fn start_explain(this: &SharedRef, ctx: &egui::Context, regenerate: bool) {
    // スマホでは解説を読みやすいようシートを全体まで上げる
    dom::raise_sheet(dom::Sheet::Full);
    begin_explain(this, ctx, regenerate);
}

/// 解説を始める（シートの高さは変えない）。
fn begin_explain(this: &SharedRef, ctx: &egui::Context, regenerate: bool) {
    let (req, seq, signal) = {
        let mut s = this.borrow_mut();
        let Some(sel) = s.selection.clone() else {
            return;
        };
        s.explain.abort();
        s.explain.markdown.clear();
        s.explain.from_cache = false;
        s.explain.clear_tags();
        s.explain.knowledge.clear();
        s.explain.knowledge_add = KnowledgeAddPhase::Idle;
        s.explain.chat.reset();
        s.explain.target = Some((sel.mode, sel.text.clone()));

        // オフの機能では解説しない（設定を変えたあとなら、使える種類に切り替える）
        if !s.features.allows(sel.mode, s.explain.style) {
            match s.features.default_style(sel.mode) {
                Some(style) => s.explain.style = style,
                None => {
                    s.explain.phase = ExplainPhase::Error(FEATURES_OFF_MESSAGE.into());
                    return;
                }
            }
        }
        if sel.text.chars().count() > MAX_TEXT_CHARS {
            s.explain.phase = ExplainPhase::Error(format!(
                "選択が長すぎます（上限 {MAX_TEXT_CHARS} 文字）。もう少し短く選択してください。"
            ));
            return;
        }
        let controller = match AbortController::new() {
            Ok(c) => c,
            Err(_) => {
                s.explain.phase = ExplainPhase::Error("AbortController を作成できません".into());
                return;
            }
        };
        let signal = controller.signal();
        s.explain.controller = Some(controller);
        s.explain.phase = ExplainPhase::Connecting;
        let req = ExplainRequest {
            mode: sel.mode,
            context: clip_context(&sel.context, &sel.text, MAX_CONTEXT_CHARS),
            text: sel.text,
            regenerate,
            slash: s.show_slash,
            style: s.explain.style,
        };
        (req, s.explain.seq, signal)
    };
    ctx.request_repaint();
    let req_info = SelectionInfo {
        text: req.text.clone(),
        context: req.context.clone(),
        mode: req.mode,
    };
    record_history(this, ctx, &req_info, Vec::new());

    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let on_event = {
            let this = this.clone();
            let ctx = ctx.clone();
            move |ev: paper_reader_shared::SseEvent| {
                if ev.event == sse_event::KNOWLEDGE {
                    let refs: Vec<KnowledgeRef> =
                        serde_json::from_str(&ev.data).unwrap_or_default();
                    let mut s = this.borrow_mut();
                    if s.explain.seq == seq {
                        s.explain.knowledge = refs;
                        ctx.request_repaint();
                    }
                    return;
                }
                if ev.event == sse_event::TAGS {
                    let tags: Vec<ExplainTag> = serde_json::from_str(&ev.data).unwrap_or_default();
                    let ids: Vec<String> = tags.iter().map(|t| t.tag_id.clone()).collect();
                    {
                        let mut s = this.borrow_mut();
                        if s.explain.seq != seq {
                            return;
                        }
                        let e = &mut s.explain;
                        e.tags = tags;
                        e.tags_received = true;
                        e.selected_tag = None;
                        s.grammar_stale = true;
                    }
                    // 履歴に文法項目を残す（出現回数の集計に使う）
                    if !ids.is_empty() {
                        record_history(&this, &ctx, &req_info, ids);
                    }
                    ctx.request_repaint();
                    return;
                }
                let mut s = this.borrow_mut();
                if s.explain.seq != seq {
                    return;
                }
                let e = &mut s.explain;
                match ev.event.as_str() {
                    sse_event::QUEUED => e.phase = ExplainPhase::Queued,
                    sse_event::STARTED => e.phase = ExplainPhase::Connecting,
                    sse_event::CACHED => e.from_cache = true,
                    sse_event::TOKEN => {
                        e.phase = ExplainPhase::Streaming;
                        e.markdown.push_str(&ev.data);
                    }
                    sse_event::DONE => {
                        e.phase = ExplainPhase::Done;
                        e.controller = None;
                    }
                    sse_event::ERROR => {
                        e.phase = ExplainPhase::Error(ev.data);
                        e.controller = None;
                    }
                    _ => {}
                }
                ctx.request_repaint();
            }
        };
        let result = crate::api::stream_explain(&req, &signal, on_event).await;
        // 完了した解説はキャッシュされ、履歴の「解説あり」が変わる
        this.borrow_mut().history_stale = true;

        let failed = {
            let mut s = this.borrow_mut();
            if s.explain.seq != seq || signal.aborted() {
                return;
            }
            let e = &mut s.explain;
            e.controller = None;
            match result {
                Err(msg) => {
                    e.phase = ExplainPhase::Error(msg);
                    true
                }
                // done も error も来ないまま閉じられた
                Ok(()) if e.phase.is_running() => {
                    e.phase = ExplainPhase::Error("サーバーとの接続が途中で切れました".into());
                    true
                }
                Ok(()) => matches!(e.phase, ExplainPhase::Error(_)),
            }
        };
        ctx.request_repaint();
        if failed {
            // LLM が止まっている可能性があるのでステータスを更新する
            refresh_health(&this, &ctx);
        }
    });
}

/// 表示中の解説から、LLM が用語と要点を整理して知識に登録する。
pub fn add_knowledge(this: &SharedRef, ctx: &egui::Context) {
    let (req, seq) = {
        let mut s = this.borrow_mut();
        let paper_id = s.paper_ref().map(|(id, _)| id);
        let Some(sel) = s.selection.clone() else {
            return;
        };
        let e = &mut s.explain;
        if e.phase != ExplainPhase::Done
            || e.markdown.trim().is_empty()
            || e.knowledge_add == KnowledgeAddPhase::Adding
        {
            return;
        }
        e.knowledge_add = KnowledgeAddPhase::Adding;
        let req = KnowledgeAdd {
            mode: sel.mode,
            context: clip_context(&sel.context, &sel.text, MAX_CONTEXT_CHARS),
            text: sel.text,
            explanation: e.markdown.chars().take(MAX_CHAT_ANSWER_CHARS).collect(),
            paper_id,
        };
        (req, e.seq)
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::add_knowledge(&req).await;
        let mut s = this.borrow_mut();
        s.knowledge.stale = true;
        // 別の解説に移っていたら、結果は一覧にだけ反映する
        if s.explain.seq != seq {
            return;
        }
        s.explain.knowledge_add = match result {
            Ok(item) => KnowledgeAddPhase::Added(item.term),
            Err(e) => KnowledgeAddPhase::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 知識の一覧を読み直す。
pub fn refresh_knowledge(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        if s.knowledge.loading {
            return;
        }
        s.knowledge.loading = true;
        s.knowledge.stale = false;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_knowledge().await;
        let mut s = this.borrow_mut();
        s.knowledge.loading = false;
        match result {
            Ok(list) => {
                s.knowledge.list = Some(list);
                s.knowledge.error = None;
            }
            Err(e) => s.knowledge.error = Some(e),
        }
        ctx.request_repaint();
    });
}

/// 学習ランキングを読み直す。`reset` なら、その時刻（UNIX 秒。0 ならこれまでの全部）から数え直す。
pub fn refresh_ranking(this: &SharedRef, ctx: &egui::Context, reset: Option<i64>) {
    {
        let mut s = this.borrow_mut();
        if s.ranking.loading {
            return;
        }
        s.ranking.loading = true;
        s.ranking.stale = false;
        s.ranking.confirm_reset = false;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = match reset {
            Some(since) => crate::api::reset_ranking(since).await,
            None => crate::api::fetch_ranking().await,
        };
        let mut s = this.borrow_mut();
        s.ranking.loading = false;
        match result {
            Ok(r) => {
                s.ranking.data = Some(r);
                s.ranking.error = None;
            }
            Err(e) => s.ranking.error = Some(e),
        }
        ctx.request_repaint();
    });
}

/// 知識を 1 件消す。
pub fn delete_knowledge(this: &SharedRef, ctx: &egui::Context, id: i64) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_knowledge(id).await;
        let mut s = this.borrow_mut();
        match result {
            Ok(()) => {
                if let Some(list) = &mut s.knowledge.list {
                    list.items.retain(|i| i.id != id);
                }
                s.knowledge.error = None;
            }
            Err(e) => s.knowledge.error = Some(e),
        }
        ctx.request_repaint();
    });
}

/// 解説の種類を切り替え、その種類で解説し直す（保存済みならすぐに出る）。同じ種類なら何もしない。
pub fn set_explain_style(this: &SharedRef, ctx: &egui::Context, style: ExplainStyle) {
    {
        let mut s = this.borrow_mut();
        let Some(mode) = s.selection.as_ref().map(|sel| sel.mode) else {
            return;
        };
        if s.explain.style == style || !s.features.allows(mode, style) {
            return;
        }
        s.explain.style = style;
    }
    start_explain(this, ctx, false);
}

/// 選択に使える機能がすべてオフのときの知らせ。
pub const FEATURES_OFF_MESSAGE: &str =
    "この選択に使える機能はオフです（\u{E272} の「機能のオン・オフと優先順」でオンにできます）";

/// 機能の設定をサーバーから読む（ログイン後に 1 回）。読めなければ既定（すべてオン）のまま動く。
pub fn ensure_features(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        if s.features_requested {
            return;
        }
        s.features_requested = true;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_settings().await;
        let mut s = this.borrow_mut();
        match r {
            Ok(settings) => {
                s.features = settings.features.normalized();
                s.features_error = None;
            }
            Err(e) => s.features_error = Some(format!("機能の設定を読めません: {e}")),
        }
        ctx.request_repaint();
    });
}

/// 機能の設定を変えて保存する（アカウントごと）。画面にはすぐ反映し、保存は後から行う。
pub fn set_features(this: &SharedRef, ctx: &egui::Context, features: FeatureSettings) {
    let features = features.normalized();
    {
        let mut s = this.borrow_mut();
        if s.features == features {
            return;
        }
        // 補助輪モードをオンにしたら、選んだらすぐ解説し、英文はスラッシュリーディングも付ける
        // （あとから個別にオフにできる）
        if features.guided && !s.features.guided {
            s.set_auto_explain(AutoExplain::GUIDED);
            s.set_show_slash(true);
        }
        s.features = features.clone();
        s.features_error = None;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let body = paper_reader_shared::UserSettings { features };
        if let Err(e) = crate::api::put_settings(&body).await {
            this.borrow_mut().features_error = Some(format!("機能の設定を保存できません: {e}"));
            ctx.request_repaint();
        }
    });
}

/// 進行中の解説を止める（受信済みの部分は残す）。
pub fn stop_explain(this: &SharedRef) {
    let mut s = this.borrow_mut();
    if s.explain.phase.is_running() {
        s.explain.abort();
        s.explain.phase = ExplainPhase::Error("中止しました".into());
    }
}

/// チャットを開く（閉じても会話は残る）。
pub fn open_chat(this: &SharedRef) {
    // スマホでは会話を読みやすいようシートを全体まで上げる
    dom::raise_sheet(dom::Sheet::Full);
    let mut s = this.borrow_mut();
    let chat = &mut s.explain.chat;
    chat.open = true;
    chat.focus_input = true;
    chat.scroll_to_question = true;
}

pub fn close_chat(this: &SharedRef) {
    this.borrow_mut().explain.chat.open = false;
}

/// 続けて質問する。受け付けたら true（回答の生成中・空の質問は受け付けない）。
/// 直前の質問が失敗していたら、その質問は置き換える。
pub fn send_chat(this: &SharedRef, ctx: &egui::Context, question: &str) -> bool {
    let question: String = question
        .trim()
        .chars()
        .take(MAX_CHAT_QUESTION_CHARS)
        .collect();
    let (req, seq, signal) = {
        let mut s = this.borrow_mut();
        let Some(sel) = s.selection.clone() else {
            return false;
        };
        if question.is_empty() || s.explain.phase.is_running() || s.explain.chat.phase.is_running()
        {
            return false;
        }
        let Ok(controller) = AbortController::new() else {
            return false;
        };
        let signal = controller.signal();
        let explanation: String = s
            .explain
            .markdown
            .chars()
            .take(MAX_CHAT_ANSWER_CHARS)
            .collect();
        let style = s.explain.style;
        let web_available = matches!(&s.health, HealthStatus::Ok(h) if h.web_search);
        let chat = &mut s.explain.chat;
        chat.abort();
        chat.pending_sources.clear();
        if chat.turns.last().is_some_and(|t| t.role == ChatRole::User) {
            chat.turns.pop();
        }
        chat.turns.push(ChatMessage {
            role: ChatRole::User,
            content: question,
        });
        chat.answer.clear();
        chat.phase = ExplainPhase::Connecting;
        chat.controller = Some(controller);
        chat.scroll_to_question = true;
        let req = ChatRequest {
            mode: sel.mode,
            context: clip_context(&sel.context, &sel.text, MAX_CONTEXT_CHARS),
            text: sel.text,
            explanation,
            style,
            messages: recent_chat_messages(&chat.turns).to_vec(),
            web_search: web_available && chat.web_search,
        };
        (req, chat.seq, signal)
    };
    ctx.request_repaint();

    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let on_event = {
            let this = this.clone();
            let ctx = ctx.clone();
            move |ev: paper_reader_shared::SseEvent| {
                let mut s = this.borrow_mut();
                let chat = &mut s.explain.chat;
                if chat.seq != seq {
                    return;
                }
                match ev.event.as_str() {
                    sse_event::QUEUED => chat.phase = ExplainPhase::Queued,
                    sse_event::STARTED => chat.phase = ExplainPhase::Connecting,
                    sse_event::TOKEN => {
                        chat.phase = ExplainPhase::Streaming;
                        chat.answer.push_str(&ev.data);
                    }
                    sse_event::SOURCES => {
                        chat.pending_sources = serde_json::from_str(&ev.data).unwrap_or_default();
                    }
                    sse_event::DONE => chat.finish(),
                    sse_event::ERROR => {
                        chat.phase = ExplainPhase::Error(ev.data);
                        chat.controller = None;
                    }
                    _ => {}
                }
                ctx.request_repaint();
            }
        };
        let result = crate::api::stream_chat(&req, &signal, on_event).await;
        let failed = {
            let mut s = this.borrow_mut();
            let chat = &mut s.explain.chat;
            if chat.seq != seq || signal.aborted() {
                return;
            }
            chat.controller = None;
            match result {
                Err(msg) => chat.phase = ExplainPhase::Error(msg),
                // done も error も来ないまま閉じられた
                Ok(()) if chat.phase.is_running() => {
                    chat.phase = ExplainPhase::Error("サーバーとの接続が途中で切れました".into());
                }
                Ok(()) => {}
            }
            matches!(chat.phase, ExplainPhase::Error(_))
        };
        ctx.request_repaint();
        if failed {
            refresh_health(&this, &ctx);
        }
    });
    true
}

/// 回答の生成を止める。受信できた分は残し、まだ何も無ければ質問を入力欄に戻す。
pub fn stop_chat(this: &SharedRef) {
    let mut s = this.borrow_mut();
    let chat = &mut s.explain.chat;
    if !chat.phase.is_running() {
        return;
    }
    chat.abort();
    if chat.answer.trim().is_empty() {
        chat.restore_input = chat.turns.pop().map(|t| t.content);
        chat.answer.clear();
        chat.phase = ExplainPhase::Idle;
    } else {
        chat.finish();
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

/// 入力欄の内容が論文の URL / arXiv ID なら開き、それ以外なら検索する。
pub fn submit_input(this: &SharedRef, ctx: &egui::Context, input: &str) {
    let input = input.trim();
    if input.is_empty() {
        return;
    }
    match paper_url_from_input(input) {
        Some(url) => open_paper(this, ctx, url),
        None => search(this, ctx, input),
    }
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
    }
}

/// 引用文献のカードのボタン（論文を開く・題名で探す）。
pub fn on_cite_action(this: &SharedRef, ctx: &egui::Context, action: crate::cite_peek::CiteAction) {
    use crate::cite_peek::CiteAction;
    match action {
        CiteAction::Open(id) => {
            // 引用から開いたことを、読み進めた道すじに残す
            open_paper_via(this, ctx, format!("https://arxiv.org/abs/{id}"), true);
        }
        CiteAction::Search(title) => crate::library_view::search_direct(
            this,
            ctx,
            &paper_reader_shared::title_search_query(&title),
        ),
    }
    ctx.request_repaint();
}

/// 読み進めた道すじで、今の論文の親（元の論文）へ戻る（#72）。
pub fn trail_back(this: &SharedRef, ctx: &egui::Context) {
    let id = this.borrow_mut().trail.back().map(str::to_string);
    if let Some(id) = id {
        open_by_id(this, ctx, &id);
    }
}

/// 読み進めた道すじの `idx` の論文へ移る（枝は増やさない）。
pub fn trail_jump(this: &SharedRef, ctx: &egui::Context, idx: usize) {
    let id = this.borrow_mut().trail.jump_to(idx).map(str::to_string);
    if let Some(id) = id {
        open_by_id(this, ctx, &id);
    }
}

/// 論文の ID で開く。PDF（`pdf-<番号>`）は自分の PDF の一覧から探して開く。
pub fn open_by_id(this: &SharedRef, ctx: &egui::Context, id: &str) {
    let Some(pdf) = paper_reader_shared::pdf::pdf_id_of(id) else {
        open_paper(this, ctx, paper_reader_shared::paper_open_url(id));
        return;
    };
    // 一覧を待つ間も今の表示は残すが、番号は先に取る（前の要求を追い越し、後の要求に追い越されるように）
    let ticket = this.borrow_mut().open_seq.issue();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_pdfs().await;
        if !this.borrow().open_seq.is_latest(ticket) {
            return;
        }
        let found = result
            .map_err(|e| format!("PDF を開けません: {e}"))
            .and_then(|list| {
                list.items
                    .into_iter()
                    .find(|i| i.id == pdf)
                    .ok_or_else(|| "この PDF はもう一覧にありません".to_string())
            });
        match found {
            Ok(item) => open_pdf(&this, &ctx, item),
            Err(e) => {
                {
                    let mut s = this.borrow_mut();
                    s.trail.cancel_pending();
                    // 追い越した要求が「読み込み中」にしていたら、そのまま残さない
                    if matches!(s.paper, PaperStatus::Loading) {
                        s.paper = PaperStatus::Error(e.clone());
                    }
                }
                toast(&this, &ctx, e, true);
            }
        }
    });
}

/// キーワードを論文ライブラリで探す（#87。読む画面の検索はやめ、検索は論文ライブラリにまとめた）。
pub fn search(this: &SharedRef, ctx: &egui::Context, query: &str) {
    crate::search_input::set_value(crate::search_input::Field::Library, query);
    crate::search_input::set_value(crate::search_input::Field::Search, "");
    crate::library_view::open(this, ctx);
    crate::library_view::search(this, ctx, query);
}

/// いま読んでいる段落（本文で選択中ならその段落、無ければ画面のいちばん上の段落）に付箋を貼る。
/// 印はすぐに付け、保存は後から行う（失敗したら元に戻す）。
pub fn place_bookmark(this: &SharedRef, ctx: &egui::Context) {
    let Some(paper) = this.borrow().paper_ref() else {
        return;
    };
    // 本文の選択を覚えていても、アプリ側で解除していれば使わない
    let use_selection = this.borrow().selection.is_some();
    if paper_reader_shared::pdf::pdf_id_of(&paper.0).is_some() {
        place_pdf_bookmark(this, ctx, paper, use_selection);
        return;
    }
    let Some(dom::ReadingLine {
        block,
        offset,
        snippet,
    }) = dom::reading_line(use_selection)
    else {
        this.borrow_mut().bookmark_error = Some("付箋を貼る行が見つかりません".into());
        return;
    };
    dom::show_bookmark(block, offset, &snippet, dom::BookmarkScroll::None);
    let req = paper_reader_shared::BookmarkPut {
        paper_id: paper.0.clone(),
        block,
        offset,
        snippet,
    };
    save_bookmark(this, ctx, paper, req);
}

/// 印を付けた付箋を画面の状態に入れ、サーバーに保存する。
fn save_bookmark(
    this: &SharedRef,
    ctx: &egui::Context,
    paper: (String, String),
    req: paper_reader_shared::BookmarkPut,
) {
    let placed = paper_reader_shared::Bookmark {
        block: req.block,
        offset: req.offset,
        snippet: req.snippet.clone(),
        updated_at: (js_sys::Date::now() / 1000.0) as i64,
    };
    let edit = begin_bookmark_edit(this, Some(placed.clone()));
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::put_bookmark(&req).await;
        let result = result
            .map(|_| Some(placed))
            .map_err(|e| format!("付箋を保存できません: {e}"));
        finish_bookmark(&this, &ctx, &paper, edit, result);
    });
}

/// PDF に付箋を貼る（#112）: 選んでいる文字の行、無ければ画面のいちばん上の位置。
fn place_pdf_bookmark(
    this: &SharedRef,
    ctx: &egui::Context,
    paper: (String, String),
    use_selection: bool,
) {
    let Some((spot, snippet)) = crate::pdf_app::reading_spot(use_selection) else {
        this.borrow_mut().bookmark_error = Some("付箋を貼る位置が見つかりません".into());
        return;
    };
    let req = paper_reader_shared::pdf_bookmark::to_put(&paper.0, spot, &snippet);
    crate::pdf_app::show_bookmark(Some(spot), false);
    save_bookmark(this, ctx, paper, req);
}

/// 表示中の論文が PDF か。
fn showing_pdf(s: &Shared) -> bool {
    s.paper_ref()
        .is_some_and(|(id, _)| paper_reader_shared::pdf::pdf_id_of(&id).is_some())
}

/// 付箋の位置まで移る。
pub fn jump_to_bookmark(this: &SharedRef) {
    let mut s = this.borrow_mut();
    let Some(b) = &s.bookmark else {
        return;
    };
    if showing_pdf(&s) {
        let spot = paper_reader_shared::pdf_bookmark::spot_of(b, crate::pdf_app::page_count());
        if spot.is_none() {
            s.bookmark_error =
                Some("付箋のページが見つかりません（PDF が変わった可能性があります）".into());
        }
        crate::pdf_app::show_bookmark(spot, true);
        return;
    }
    if !dom::show_bookmark(b.block, b.offset, &b.snippet, dom::BookmarkScroll::Smooth) {
        s.bookmark_error =
            Some("付箋の行が見つかりません（論文の版が変わった可能性があります）".into());
    }
}

/// 付箋をはがす。
pub fn remove_bookmark(this: &SharedRef, ctx: &egui::Context) {
    let Some(paper) = this.borrow().paper_ref() else {
        return;
    };
    dom::clear_bookmark();
    crate::pdf_app::show_bookmark(None, false);
    let edit = begin_bookmark_edit(this, None);
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_bookmark(&paper.0).await;
        let result = result
            .map(|_| None)
            .map_err(|e| format!("付箋をはがせません: {e}"));
        finish_bookmark(&this, &ctx, &paper, edit, result);
    });
}

/// 付箋の操作を画面の状態に先に反映し、その操作の番号を取る。
fn begin_bookmark_edit(this: &SharedRef, shown: Option<paper_reader_shared::Bookmark>) -> Ticket {
    let mut s = this.borrow_mut();
    s.bookmark_error = None;
    s.papers_stale = true;
    s.bookmark = shown;
    s.bookmark_edits.begin()
}

/// 付箋の保存・はがす操作の応答を反映する。`paper` は操作した論文の (ID, 題名)。
/// 失敗したら保存してある付箋に戻す。別の論文に移っていたり、後からもう一度操作していたりしたら、
/// 付箋の表示は触らず、失敗したことだけを知らせる。
fn finish_bookmark(
    this: &SharedRef,
    ctx: &egui::Context,
    paper: &(String, String),
    edit: Ticket,
    result: Result<Option<paper_reader_shared::Bookmark>, String>,
) {
    let (id, title) = paper;
    let missed = {
        let mut s = this.borrow_mut();
        let same_paper = s.paper_ref().is_some_and(|(shown, _)| shown == *id);
        let (value, error) = match result {
            Ok(saved) => (s.bookmark_edits.succeed(edit, saved), None),
            Err(e) => (s.bookmark_edits.fail(edit), Some(e)),
        };
        match value {
            Some(value) if same_paper => {
                if s.bookmark != value {
                    show_saved_bookmark(&mut s, value);
                }
                // 先の操作があとから保存できたときは、出ている失敗の知らせを消さない
                if error.is_some() {
                    s.bookmark_error = error;
                }
                None
            }
            _ => error,
        }
    };
    if let Some(e) = missed {
        toast(this, ctx, format!("「{title}」の{e}"), true);
    }
    ctx.request_repaint();
}

/// 表示中の論文の付箋を、サーバーに保存してある `saved` の表示に直す（位置は移らない）。
fn show_saved_bookmark(s: &mut Shared, saved: Option<paper_reader_shared::Bookmark>) {
    if showing_pdf(s) {
        let spot = saved.as_ref().and_then(|b| {
            paper_reader_shared::pdf_bookmark::spot_of(b, crate::pdf_app::page_count())
        });
        crate::pdf_app::show_bookmark(spot, false);
    } else {
        match &saved {
            Some(b) => {
                dom::show_bookmark(b.block, b.offset, &b.snippet, dom::BookmarkScroll::None);
            }
            None => dom::clear_bookmark(),
        }
    }
    s.bookmark = saved;
}

/// アップロードした PDF を左ペインに表示する（pdf_app.rs。描画は Rust の hayro）。
pub fn open_pdf(this: &SharedRef, ctx: &egui::Context, item: paper_reader_shared::pdf::PdfItem) {
    let opening = begin_open(this, false);
    open_pdf_at(this, ctx, opening, item, None, None, String::new());
}

/// 論文・PDF を開く 1 回の要求。
#[derive(Debug, Clone, Copy)]
struct Opening {
    ticket: Ticket,
    /// 引用（参考文献のカード）から開いた
    via_citation: bool,
}

impl Opening {
    /// 後からほかの論文・PDF を開いていないか。応答は、これを確かめてから反映する。
    fn is_current(self, s: &Shared) -> bool {
        s.open_seq.is_latest(self.ticket)
    }
}

/// 論文・PDF を開き始める（読む画面に戻り、「読み込み中」にする）。前の要求の応答は以後反映しない。
fn begin_open(this: &SharedRef, via_citation: bool) -> Opening {
    leave_library(this);
    let mut s = this.borrow_mut();
    s.paper = PaperStatus::Loading;
    s.share_message = None;
    s.share_jump_error = None;
    s.pdf_share = None;
    Opening {
        ticket: s.open_seq.issue(),
        via_citation,
    }
}

/// 開けなかった（最新の要求だけが呼ぶ）。道すじで向かっていた先は捨てる（次に開く論文に持ち越さない）。
fn fail_open(s: &mut Shared, error: String) {
    s.trail.cancel_pending();
    s.paper = PaperStatus::Error(error);
}

/// 論文・PDF を開くときは、論文ライブラリを閉じて読む画面に戻る。
fn leave_library(this: &SharedRef) {
    let mut s = this.borrow_mut();
    if s.library.open {
        s.library.open = false;
        dom::set_library_open(false);
    }
}

/// PDF を開き、`page` があればそのページまで移る。`paper_url` は論文の URL から開いたときのその URL（共有に使う）。
fn open_pdf_at(
    this: &SharedRef,
    ctx: &egui::Context,
    opening: Opening,
    item: paper_reader_shared::pdf::PdfItem,
    page: Option<u32>,
    paper_url: Option<String>,
    quote: String,
) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        // 前の論文の選択・付箋の印などを片付けてから描く
        dom::set_paper_html("", &item.title);
        let is_current = || opening.is_current(&this.borrow());
        let result = crate::pdf_app::open(&item.file_url(), is_current).await;
        let bookmark_load = {
            let mut s = this.borrow_mut();
            match result {
                // 追い越された: 今の表示・道すじ・見た論文の記録には何も反映しない
                Ok(crate::pdf_app::Opened::Superseded) => return,
                Ok(crate::pdf_app::Opened::Shown) => {
                    if let Some(page) = page {
                        crate::pdf_app::scroll_to_page(page);
                    }
                    // 選んだ範囲のリンク（#93）: そのページでその文字を探して選ぶ
                    if !quote.is_empty() {
                        crate::pdf_app::find_quote(page.unwrap_or(1), quote);
                    }
                    s.pdf_share = Some((item.id, item.share_key.clone(), paper_url.clone()));
                    s.bookmark = None;
                    s.bookmark_edits.reset(None);
                    s.bookmark_error = None;
                    s.papers_stale = true;
                    s.selection = None;
                    s.dict = DictStatus::Idle;
                    s.abort_dict_ai();
                    s.selection_seq.issue();
                    s.explain.reset();
                    s.history_stale = true;
                    s.tab = Tab::Explain;
                    if dom::is_mobile() {
                        dom::set_sheet(dom::Sheet::Peek);
                    }
                    s.trail
                        .arrive(&item.paper_id(), &item.title, opening.via_citation);
                    s.paper = PaperStatus::Loaded {
                        id: item.paper_id(),
                        source_url: paper_url.clone().unwrap_or_else(|| item.file_url()),
                        title: item.title.clone(),
                    };
                    // 付箋の読み込みも付箋の操作の 1 つに数える（届く前に貼った付箋を上書きしない）
                    s.bookmark_edits.begin()
                }
                Err(e) => {
                    fail_open(&mut s, e);
                    ctx.request_repaint();
                    return;
                }
            }
        };
        ctx.request_repaint();
        // 見た論文に残し（#113）、付箋があればその位置へ移る（#112。共有リンクの位置があればそちらを優先し、付箋は印だけ）
        let jump = page.is_none();
        let recorded = crate::api::record_pdf_open(item.id, paper_url).await;
        let mut s = this.borrow_mut();
        if s.paper_ref().map(|(id, _)| id) != Some(item.paper_id()) {
            return;
        }
        s.papers_stale = true;
        match recorded {
            Ok(r) => {
                if let Some(bookmark) = s.bookmark_edits.succeed(bookmark_load, r.bookmark) {
                    apply_pdf_bookmark(&mut s, bookmark, jump);
                }
            }
            Err(e) => log::warn!("PDF を見た論文に残せません: {e}"),
        }
        ctx.request_repaint();
    });
}

/// 開いた PDF の付箋を印にし、`jump` ならその位置へ移る。ページが無ければ（別の版など）知らせる。
fn apply_pdf_bookmark(s: &mut Shared, bookmark: Option<paper_reader_shared::Bookmark>, jump: bool) {
    let spot = bookmark
        .as_ref()
        .and_then(|b| paper_reader_shared::pdf_bookmark::spot_of(b, crate::pdf_app::page_count()));
    if bookmark.is_some() && spot.is_none() {
        s.bookmark_error =
            Some("付箋のページが見つかりません（PDF が変わった可能性があります）".into());
    }
    crate::pdf_app::show_bookmark(spot, jump);
    s.bookmark = bookmark;
}

/// 共有リンクで開いた論文があれば開く（ログインしてから 1 度だけ）。
pub fn open_pending_share(this: &SharedRef, ctx: &egui::Context) {
    let pdf = this.borrow_mut().pending_pdf_share.take();
    if let Some(target) = pdf {
        dom::clear_share_link();
        open_shared_pdf(this, ctx, target);
        return;
    }
    let Some(target) = this.borrow_mut().pending_share.take() else {
        return;
    };
    dom::clear_share_link();
    this.borrow_mut().share_jump = target.position;
    open_paper(this, ctx, target.paper_url);
}

/// PDF の共有リンクを開く（サーバーが自分の PDF に加えてから描く）。
pub fn open_shared_pdf(
    this: &SharedRef,
    ctx: &egui::Context,
    target: paper_reader_shared::share::PdfShareTarget,
) {
    let opening = begin_open(this, false);
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::import_shared_pdf(&target.key).await;
        if result.is_ok() {
            crate::pdf_view::mark_list_stale();
        }
        if !opening.is_current(&this.borrow()) {
            return;
        }
        match result {
            Ok(item) => {
                open_pdf_at(&this, &ctx, opening, item, target.page, None, target.quote);
            }
            Err(e) => {
                fail_open(&mut this.borrow_mut(), e);
                ctx.request_repaint();
            }
        }
    });
}

/// 共有するもの
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareKind {
    /// 読んでいる位置（選択中の段落、無ければ画面のいちばん上の段落）をこのアプリで開くリンク
    Position,
    /// 論文をこのアプリで開くリンク
    Paper,
    /// 元の論文の URL（arXiv など。アプリの外でも開ける）
    Source,
}

/// 表示中の論文のリンクをクリップボードに入れる（ボタンを押した処理の中で呼ぶ）。
pub fn copy_share_link(this: &SharedRef, ctx: &egui::Context, kind: ShareKind) {
    use paper_reader_shared::share::{SharePosition, ShareTarget, share_query, snippet_hash};
    let pdf_share = this.borrow().current_pdf_share();
    if let Some(share) = pdf_share {
        copy_pdf_share_link(this, ctx, kind, share);
        return;
    }
    let source_url = match &this.borrow().paper {
        PaperStatus::Loaded { source_url, .. } => source_url.clone(),
        _ => return,
    };
    let text = match kind {
        ShareKind::Source => Some(source_url),
        ShareKind::Paper | ShareKind::Position => {
            let position = if kind == ShareKind::Position {
                let use_selection = this.borrow().selection.is_some();
                match dom::reading_line(use_selection) {
                    Some(line) => Some(SharePosition {
                        block: line.block,
                        hash: snippet_hash(&dom::snippet_key(&line.snippet)),
                        quote: String::new(),
                    }),
                    None => {
                        this.borrow_mut().share_message =
                            Some((false, "リンクにする行が見つかりません".into()));
                        return;
                    }
                }
            } else {
                None
            };
            dom::origin().map(|origin| {
                format!(
                    "{origin}/{}",
                    share_query(&ShareTarget {
                        paper_url: source_url,
                        position,
                    })
                )
            })
        }
    };
    let Some(text) = text else {
        this.borrow_mut().share_message = Some((false, "リンクを作れません".into()));
        return;
    };
    copy_to_clipboard(this, ctx, text);
}

/// 表示中の PDF のリンクをクリップボードに入れる。論文の URL から開いた PDF（ChemRxiv など）は、論文のリンクにする。
fn copy_pdf_share_link(
    this: &SharedRef,
    ctx: &egui::Context,
    kind: ShareKind,
    (_, key, paper_url): (i64, String, Option<String>),
) {
    use paper_reader_shared::share::{PdfShareTarget, ShareTarget, pdf_share_query, share_query};
    let page = if kind == ShareKind::Position {
        match crate::pdf_app::current_page() {
            Some(p) => Some(p),
            None => {
                this.borrow_mut().share_message =
                    Some((false, "リンクにするページが見つかりません".into()));
                return;
            }
        }
    } else {
        None
    };
    let text = match (kind, paper_url) {
        (ShareKind::Source, Some(url)) => Some(url),
        (ShareKind::Source, None) => None,
        // 論文の PDF は、ページの位置が要らなければ論文のリンクにする（受け取った人は論文として開ける）
        (ShareKind::Paper, Some(url)) => dom::origin().map(|origin| {
            format!(
                "{origin}/{}",
                share_query(&ShareTarget {
                    paper_url: url,
                    position: None,
                })
            )
        }),
        _ if paper_reader_shared::pdf::is_share_key(&key) => {
            register_pdf_link(this, ctx, &key);
            dom::origin().map(|origin| {
                format!(
                    "{origin}/{}",
                    pdf_share_query(&PdfShareTarget {
                        key,
                        page,
                        quote: String::new(),
                    })
                )
            })
        }
        _ => None,
    };
    let Some(text) = text else {
        this.borrow_mut().share_message = Some((false, "リンクを作れません".into()));
        return;
    };
    copy_to_clipboard(this, ctx, text);
}

/// 選んだ文字を、その位置を開くリンクと一緒に引用の形でクリップボードに入れる（#93）。
/// HTML は選んだ段落、PDF は選んだページへのリンクに選んだ文字を入れ、開いた人の画面でその文字に印を付ける。
/// ボタンを押した処理の中で呼ぶ。
pub fn copy_quote(
    this: &SharedRef,
    ctx: &egui::Context,
    quote: &str,
    format: paper_reader_shared::share::CiteFormat,
) {
    use paper_reader_shared::share::{
        PdfShareTarget, SharePosition, ShareTarget, citation, link_quote, pdf_share_query,
        share_query, snippet_hash,
    };
    let quote = quote.trim();
    if quote.is_empty() {
        toast(this, ctx, "引用する文字を選んでください", true);
        return;
    }
    let Some(origin) = dom::origin() else {
        toast(this, ctx, "リンクを作れません", true);
        return;
    };
    let title = match &this.borrow().paper {
        PaperStatus::Loaded { title, .. } => title.clone(),
        _ => return,
    };
    let pdf_share = this.borrow().current_pdf_share();
    let link = if let Some((_, key, _)) = pdf_share {
        if !paper_reader_shared::pdf::is_share_key(&key) {
            toast(this, ctx, "この PDF はリンクにできません", true);
            return;
        }
        let page = crate::pdf_app::selected_quote()
            .map(|(page, _)| page)
            .or_else(crate::pdf_app::current_page);
        register_pdf_link(this, ctx, &key);
        format!(
            "{origin}/{}",
            pdf_share_query(&PdfShareTarget {
                key,
                page,
                quote: link_quote(quote),
            })
        )
    } else {
        let source_url = match &this.borrow().paper {
            PaperStatus::Loaded { source_url, .. } => source_url.clone(),
            _ => return,
        };
        let Some(line) = dom::reading_line(true) else {
            toast(this, ctx, "選んだ所の段落が見つかりません", true);
            return;
        };
        format!(
            "{origin}/{}",
            share_query(&ShareTarget {
                paper_url: source_url,
                position: Some(SharePosition {
                    block: line.block,
                    hash: snippet_hash(&dom::snippet_key(&line.snippet)),
                    quote: link_quote(quote),
                }),
            })
        )
    };
    let text = citation(format, quote, &title, &link);
    let Some(promise) = dom::write_clipboard(&text) else {
        toast(
            this,
            ctx,
            "この接続ではクリップボードを使えません（HTTPS で開いてください）",
            true,
        );
        return;
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
            toast(&this, &ctx, "引用とリンクをコピーしました", false);
        } else {
            toast(&this, &ctx, "コピーできません", true);
        }
    });
}

/// 表示中の論文を QR にして見せる（#96）。論文の ID・題名・著者と、自分のタグ・メモを運ぶ。
pub fn show_paper_qr(this: &SharedRef, ctx: &egui::Context) {
    use paper_reader_shared::paper_packet::{PaperPacket, encode_paper};
    let (id, title) = match &this.borrow().paper {
        PaperStatus::Loaded { id, title, .. } => (id.clone(), title.clone()),
        _ => return,
    };
    let key = paper_reader_shared::library::arxiv_base_id(&id)
        .unwrap_or(&id)
        .to_string();
    let packet = PaperPacket {
        id: key.clone(),
        title: title.clone(),
        authors: crate::mylib_view::cached_authors(&key),
        tags: crate::mylib_view::cached_tags(&key),
        note: crate::note_view::cached_mine(&key).unwrap_or_default(),
    };
    let result = encode_paper(&packet, paper_reader_shared::issue_qr::QR_CHUNK_CHARS)
        .and_then(|chunks| crate::paper_qr::open(&chunks, &title));
    if let Err(e) = result {
        toast(this, ctx, format!("QR にできません: {e}"), true);
    }
}

/// 共有リンク（QR で読んだものなど）の論文を開く。位置があればそこへ移る。
pub fn open_share_target(
    this: &SharedRef,
    ctx: &egui::Context,
    target: paper_reader_shared::share::ShareTarget,
) {
    this.borrow_mut().share_jump = target.position;
    open_paper(this, ctx, target.paper_url);
}

/// PDF のリンクを受け取った人が開けるよう、リンクだけの共有として記録する（一覧には出さない）。
fn register_pdf_link(this: &SharedRef, ctx: &egui::Context, key: &str) {
    let req = paper_reader_shared::publish::SharePut {
        kind: paper_reader_shared::publish::PublishKind::Pdf,
        ref_id: key.to_string(),
        title: String::new(),
        authors: vec![],
        note: String::new(),
        listed: false,
        groups: vec![],
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::put_share(&req).await {
            toast(&this, &ctx, format!("リンクを共有できません: {e}"), true);
        }
    });
}

/// 論文ライブラリのツリーを Markdown でクリップボードに入れる。
pub fn copy_library_tree(this: &SharedRef, ctx: &egui::Context) {
    let text = paper_reader_shared::share::tree_markdown(&this.borrow().library.nodes);
    if text.is_empty() {
        this.borrow_mut().share_message =
            Some((false, "論文グラフに保存した論文がありません".into()));
        return;
    }
    copy_to_clipboard(this, ctx, text);
}

pub(crate) fn copy_to_clipboard(this: &SharedRef, ctx: &egui::Context, text: String) {
    this.borrow_mut().share_message = None;
    let Some(promise) = dom::write_clipboard(&text) else {
        this.borrow_mut().share_message = Some((
            false,
            "この接続ではクリップボードを使えません（HTTPS で開いてください）".into(),
        ));
        return;
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let ok = wasm_bindgen_futures::JsFuture::from(promise).await.is_ok();
        this.borrow_mut().share_message = Some(if ok {
            (true, "\u{E182} コピーしました".into())
        } else {
            (false, "コピーできません".into())
        });
        ctx.request_repaint();
    });
}

/// 論文を読み込んで左ペインに表示する。
pub fn open_paper(this: &SharedRef, ctx: &egui::Context, url: String) {
    open_paper_via(this, ctx, url, false);
}

/// `via_citation` は、引用（参考文献のカード）から開いたことを読み進めた道すじに残すか。
fn open_paper_via(this: &SharedRef, ctx: &egui::Context, url: String, via_citation: bool) {
    let opening = begin_open(this, via_citation);
    // 共有リンクの位置は、そのリンクで開くこの 1 回だけに使う
    let jump = this.borrow_mut().share_jump.take();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_paper(&url).await;
        let pdf = result.as_ref().ok().and_then(|p| p.pdf.clone());
        if pdf.is_some() {
            crate::pdf_view::mark_list_stale();
        }
        // 待っている間にほかの論文・PDF を開いたら、成功でも失敗でも今の表示に反映しない
        if !opening.is_current(&this.borrow()) {
            return;
        }
        // 本文が PDF しか無い論文（ChemRxiv など）は、サーバーが保存した PDF を PDF 表示で開く
        if let Some(pdf) = pdf {
            open_pdf_at(&this, &ctx, opening, pdf, None, Some(url), String::new());
            return;
        }
        let mut s = this.borrow_mut();
        match result {
            Ok(paper) => {
                // PDF を表示していたら閉じる
                crate::pdf_app::close();
                dom::set_paper_html(&paper.html, &paper.title);
                // 付箋があれば、続きから読めるようその位置まで移る（共有リンクの位置があればそちらへ移り、付箋は印だけ）
                s.bookmark_error = None;
                let bookmark_scroll = if jump.is_some() {
                    dom::BookmarkScroll::None
                } else {
                    dom::BookmarkScroll::Instant
                };
                if let Some(b) = &paper.bookmark
                    && !dom::show_bookmark(b.block, b.offset, &b.snippet, bookmark_scroll)
                {
                    s.bookmark_error = Some(
                        "付箋の行が見つかりません（論文の版が変わった可能性があります）".into(),
                    );
                }
                if let Some(pos) = &jump
                    && !dom::show_shared_position(pos)
                {
                    s.share_jump_error = Some(
                        "共有リンクの位置が見つかりません（論文の版が変わった可能性があります）"
                            .into(),
                    );
                }
                s.bookmark = paper.bookmark.clone();
                s.bookmark_edits.reset(paper.bookmark);
                s.selection = None;
                s.dict = DictStatus::Idle;
                s.abort_dict_ai();
                s.selection_seq.issue();
                s.explain.reset();
                if let Some(pos) = &jump
                    && !pos.quote.is_empty()
                    && !dom::highlight_shared_quote(pos)
                {
                    s.share_jump_error =
                        Some("共有リンクの引用の文字が見つかりません（論文の版が変わった可能性があります）".into());
                }
                s.history_stale = true;
                s.papers_stale = true;
                s.tab = Tab::Explain;
                // スマホでは本文を広く見せる
                if dom::is_mobile() {
                    dom::set_sheet(dom::Sheet::Peek);
                }
                s.trail
                    .arrive(&paper.id, &paper.title, opening.via_citation);
                s.paper = PaperStatus::Loaded {
                    id: paper.id,
                    title: paper.title,
                    source_url: paper.source_url,
                };
            }
            // 失敗しても表示中の論文と選択はそのまま残す
            Err(e) => fail_open(&mut s, e),
        }
        ctx.request_repaint();
    });
}

/// 表示中の論文の履歴に追加する（論文を開いていなければ何もしない）。
/// `tags` は英文で検出した文法タグの id（空なら既存の値を残す）。
fn record_history(this: &SharedRef, ctx: &egui::Context, info: &SelectionInfo, tags: Vec<String>) {
    let Some((paper_id, paper_title)) = this.borrow().paper_ref() else {
        return;
    };
    let record = HistoryRecord {
        paper_id,
        paper_title,
        mode: info.mode,
        // 解説のキャッシュキーと揃えるため、解説で送るのと同じ切り詰めをする
        context: clip_context(&info.context, &info.text, MAX_CONTEXT_CHARS),
        text: info.text.clone(),
        tags,
    };
    if record.text.chars().count() > MAX_TEXT_CHARS {
        return;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::post_history(&record).await {
            log::warn!("履歴を保存できません: {e}");
        }
        this.borrow_mut().history_stale = true;
        ctx.request_repaint();
    });
}

/// 履歴を読み込む。
pub fn refresh_history(this: &SharedRef, ctx: &egui::Context) {
    let (seq, paper) = {
        let mut s = this.borrow_mut();
        s.history_stale = false;
        let seq = s.history_seq.issue();
        let paper = match s.history_scope {
            // 見た論文の一覧は refresh_papers で読む
            HistoryScope::Papers => {
                s.papers_stale = true;
                return;
            }
            HistoryScope::ThisPaper => match s.paper_ref() {
                Some((id, _)) => Some(id),
                None => {
                    s.history = HistoryStatus::Loaded(Vec::new());
                    return;
                }
            },
            HistoryScope::AllPapers => None,
        };
        // 読み直しの間も一覧を残す（ちらつかないように）
        if !matches!(s.history, HistoryStatus::Loaded(_)) {
            s.history = HistoryStatus::Loading;
        }
        (seq, paper)
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_history(paper.as_deref()).await;
        let mut s = this.borrow_mut();
        if !s.history_seq.is_latest(seq) {
            return;
        }
        s.history = match result {
            Ok(r) => HistoryStatus::Loaded(r.entries),
            Err(e) => HistoryStatus::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 履歴を 1 件削除する。
pub fn delete_history_entry(this: &SharedRef, ctx: &egui::Context, id: i64) {
    // 先に一覧から消して、すぐ反映されるようにする
    if let HistoryStatus::Loaded(entries) = &mut this.borrow_mut().history {
        entries.retain(|e| e.id != id);
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::delete_history(id).await {
            log::warn!("履歴を削除できません: {e}");
            this.borrow_mut().history_stale = true;
            toast(
                &this,
                &ctx,
                format!("履歴を削除できませんでした: {e}"),
                true,
            );
        }
        ctx.request_repaint();
    });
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

/// 文法項目のチップをクリックしたとき。もう一度押すと閉じる。
pub fn select_tag(this: &SharedRef, index: usize) {
    let mut s = this.borrow_mut();
    let anchor = s
        .selection
        .as_ref()
        .map(|sel| sel.text.clone())
        .unwrap_or_default();
    let e = &mut s.explain;
    if e.selected_tag == Some(index) {
        e.selected_tag = None;
        e.highlight_found = false;
        dom::clear_highlight();
        return;
    }
    let Some(tag) = e.tags.get(index) else {
        return;
    };
    e.highlight_found = dom::highlight_span(&tag.span, &anchor);
    e.selected_tag = Some(index);
}

/// 文法項目の一覧（タグ・出現回数）を読み込む。
pub fn refresh_grammar(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        s.grammar_stale = false;
        if !matches!(s.grammar, GrammarStatus::Loaded(_)) {
            s.grammar = GrammarStatus::Loading;
        }
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_grammar_tags().await;
        this.borrow_mut().grammar = match result {
            Ok(g) => GrammarStatus::Loaded(g),
            Err(e) => GrammarStatus::Error(e),
        };
        ctx.request_repaint();
    });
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
        Tab::Search => "検索",
        Tab::History => "履歴",
        Tab::Grammar => "文法項目",
        Tab::Words => "単語帳",
    };
    FeedbackContext {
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

/// 見た論文の一覧を読み込む。
pub fn refresh_papers(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        s.papers_stale = false;
        if !matches!(s.papers, PapersStatus::Loaded(_)) {
            s.papers = PapersStatus::Loading;
        }
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_papers().await;
        this.borrow_mut().papers = match result {
            Ok(r) => PapersStatus::Loaded(r),
            Err(e) => PapersStatus::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 後で読む論文を読み込む。
pub fn refresh_read_later(this: &SharedRef, ctx: &egui::Context) {
    let seq = {
        let mut s = this.borrow_mut();
        let r = &mut s.read_later;
        if r.loading {
            return;
        }
        r.stale = false;
        r.loading = true;
        r.seq
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_read_later().await;
        {
            let mut s = this.borrow_mut();
            let r = &mut s.read_later;
            r.loading = false;
            if r.seq != seq {
                // 読み込み中に追加・削除したので、読み直す
                r.stale = true;
            } else {
                match result {
                    Ok(resp) => {
                        r.items = resp.items;
                        r.loaded = true;
                        r.load_error = None;
                    }
                    Err(e) => r.load_error = Some(e),
                }
            }
        }
        ctx.request_repaint();
    });
}

/// 後で読むの一番上に積む。
pub fn add_read_later(
    this: &SharedRef,
    ctx: &egui::Context,
    req: paper_reader_shared::ReadLaterPut,
) {
    {
        let mut s = this.borrow_mut();
        let r = &mut s.read_later;
        r.seq += 1;
        r.error = None;
        r.items.retain(|i| i.id != req.paper_id);
        r.items.insert(
            0,
            ReadLaterItem {
                id: req.paper_id.clone(),
                title: req.title.clone(),
                authors: req.authors.clone(),
                added_at: (js_sys::Date::now() / 1000.0) as i64,
            },
        );
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::put_read_later(&req).await;
        finish_read_later_change(
            &this,
            result.map_err(|e| format!("後で読むに追加できません: {e}")),
        );
        ctx.request_repaint();
    });
}

/// 後で読むから外す。
pub fn remove_read_later(this: &SharedRef, ctx: &egui::Context, id: String) {
    {
        let mut s = this.borrow_mut();
        let r = &mut s.read_later;
        r.seq += 1;
        r.error = None;
        r.items.retain(|i| i.id != id);
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_read_later(&id).await;
        finish_read_later_change(
            &this,
            result.map_err(|e| format!("後で読むから外せません: {e}")),
        );
        ctx.request_repaint();
    });
}

/// 追加・削除のあとは、成否にかかわらずサーバーの内容に合わせる。
fn finish_read_later_change(this: &SharedRef, result: Result<(), String>) {
    let mut s = this.borrow_mut();
    let r = &mut s.read_later;
    r.seq += 1;
    r.stale = true;
    if let Err(e) = result {
        r.error = Some(e);
    }
}

/// 表示中の論文・PDF を全員に公開する要求（開けない形なら None）。
pub fn publish_request(s: &Shared) -> Option<paper_reader_shared::publish::SharePut> {
    use paper_reader_shared::publish::{PublishKind, SharePut};
    let (id, title) = s.paper_ref()?;
    if let Some((_, key, paper_url)) = s.current_pdf_share() {
        // 論文のサイトから取ってきた PDF は、論文として公開する（受け取った人もサイトの論文として開ける）
        let paper_id = paper_url
            .as_deref()
            .and_then(paper_id_from_url)
            .filter(|i| paper_reader_shared::is_openable_paper_id(i));
        return Some(match paper_id {
            Some(pid) => SharePut {
                kind: PublishKind::Paper,
                ref_id: pid,
                title,
                authors: vec![],
                note: String::new(),
                listed: true,
                groups: vec![],
            },
            None => SharePut {
                kind: PublishKind::Pdf,
                ref_id: key,
                title,
                authors: vec![],
                note: String::new(),
                listed: true,
                groups: vec![],
            },
        });
    }
    if paper_reader_shared::pdf::pdf_id_of(&id).is_some() {
        return None;
    }
    Some(SharePut {
        kind: PublishKind::Paper,
        ref_id: id,
        title,
        authors: vec![],
        note: String::new(),
        listed: true,
        groups: vec![],
    })
}

/// 論文のページの URL から、この画面の論文 ID（arXiv・bioRxiv・medRxiv・ChemRxiv）。
fn paper_id_from_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let host = host.trim_start_matches("www.");
    match host {
        "arxiv.org" => path
            .strip_prefix("abs/")
            .or_else(|| path.strip_prefix("pdf/"))
            .map(|id| id.trim_end_matches(".pdf").to_string()),
        "biorxiv.org" | "medrxiv.org" => {
            // content/10.1101/2024.01.15.575123v2.full.pdf → 2024.01.15.575123
            let rest = path.strip_prefix("content/10.1101/")?;
            let suffix: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let suffix = suffix.trim_end_matches('.');
            let prefix = if host == "biorxiv.org" {
                paper_reader_shared::BIORXIV_ID_PREFIX
            } else {
                paper_reader_shared::MEDRXIV_ID_PREFIX
            };
            (!suffix.is_empty()).then(|| format!("{prefix}{suffix}"))
        }
        "chemrxiv.org" => path
            .strip_prefix("engage/chemrxiv/article-details/")
            .map(|id| format!("{}{id}", paper_reader_shared::CHEMRXIV_ID_PREFIX)),
        _ => None,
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

/// 見た論文から外す（`purge` なら保存した本文と図も消す）。
pub fn delete_recent_paper(this: &SharedRef, ctx: &egui::Context, id: String, purge: bool) {
    if let PapersStatus::Loaded(r) = &mut this.borrow_mut().papers {
        r.papers.retain(|p| p.id != id);
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::delete_paper(&id, purge).await {
            log::warn!("論文を一覧から外せません: {e}");
            toast(
                &this,
                &ctx,
                format!("論文を一覧から外せませんでした: {e}"),
                true,
            );
        }
        // キャッシュの使用量も変わるので読み直す
        this.borrow_mut().papers_stale = true;
        ctx.request_repaint();
    });
}
