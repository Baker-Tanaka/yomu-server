//! 論文ライブラリ: 論文を読む 2 ペインとは別の、全画面の検索・管理ページ。
//!
//! 作業の流れ（探す → 読む → 集める → 整理する → 共有する）に合わせて、ホーム・探す・マイ論文・整理の 4 つにまとめる。
//!
//! - ホーム: 検索欄と、続きから（見た論文）・後で読む・共有された論文の先頭を並べる
//! - AI 検索: 1 つの文章から LLM が検索キーワードを作り（`/api/library/queries`）、arXiv か全分野（OpenAlex）で順に探して結果をまとめる
//! - マイ論文: 後で読む・見た論文・PDF・共有された論文（ほかの人が公開した論文。`/api/shares`）
//! - ツリー: 見た論文・検索結果を、論文どうしの親子で整理する（`/api/library`）
//! - 自動サーチ: ツリーの末端の論文から関連論文を探し、「自動サーチ論文」として出す（`/api/library/auto-search`）
//! - 自動調査: 関連度の高い論文の概要を LLM が読み、関連度・要点・関連の理由をまとめる（`/api/library/investigate`）
//! - 引用グラフ: 中心の論文の周りに引用している論文を点で並べ、選んだ論文の引用をさらに広げる（`crate::citation_graph`）
//!
//! 自動サーチと自動調査は、ボタンを押したときだけ動かす（LLM は解説と同じ 1 件の枠を使うため）。

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, RichText};
use paper_reader_shared::library::{
    AutoSearchRequest, AutoSuggestion, INVESTIGATE_BATCH, InvestigateRequest, Investigation,
    LibraryNode, LibraryPut, QueriesRequest, descendants, is_leaf, tree_order,
};
use paper_reader_shared::publish::{PublishKind, SharePut, SharedEntry};
use paper_reader_shared::{ReadLaterPut, SearchItem, SearchSort, SearchSource};

use crate::dom;
use crate::state::{self, PapersStatus, SharedRef};
use crate::theme::{self, Palette};

/// 検索欄の案内
pub const PROMPT_HINT: &str = "探したい研究を文章で（例: 拡散モデルで分子を生成する研究）。論文の URL・arXiv ID も入れられます";
/// スマホの検索欄の案内（幅が狭いので短く）
pub const PROMPT_HINT_SHORT: &str = "探したい研究を文章で（URL も可）";
/// 内容の幅の上限（広い画面で行が長くなりすぎないように）
const MAX_CONTENT_WIDTH: f32 = 880.0;
/// ツリーの 1 段の字下げ
const INDENT: f32 = 18.0;
/// 選んだ論文の枝の外を薄くするときの不透明度（#78）
const DIMMED_OPACITY: f32 = 0.35;

/// ページの中の切り替え。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LibraryView {
    #[default]
    Home,
    Search,
    Later,
    Visited,
    Pdf,
    Shared,
    /// マイライブラリ（#73）
    Mine,
    Tree,
    Graph,
    /// タグで探す（#73）
    Tags,
}

impl LibraryView {
    const ALL: [LibraryView; 10] = [
        LibraryView::Home,
        LibraryView::Search,
        LibraryView::Mine,
        LibraryView::Later,
        LibraryView::Visited,
        LibraryView::Pdf,
        LibraryView::Shared,
        LibraryView::Tree,
        LibraryView::Graph,
        LibraryView::Tags,
    ];

    fn icon(self) -> &'static str {
        match self {
            LibraryView::Home => "🏠",
            LibraryView::Search => "🔎",
            LibraryView::Later => "📥",
            LibraryView::Visited => "🕘",
            LibraryView::Pdf => "📄",
            LibraryView::Shared => "👥",
            LibraryView::Tree => "🌳",
            LibraryView::Graph => "🕸",
            LibraryView::Mine => "⭐",
            LibraryView::Tags => "🏷",
        }
    }

    fn label(self) -> &'static str {
        match self {
            LibraryView::Home => "ホーム",
            LibraryView::Search => "論文を探す",
            LibraryView::Later => "後で読む",
            LibraryView::Visited => "見た論文",
            LibraryView::Pdf => "PDF",
            LibraryView::Shared => "共有された論文",
            LibraryView::Tree => "論文ツリー",
            LibraryView::Graph => "引用グラフ",
            LibraryView::Mine => "マイライブラリ",
            LibraryView::Tags => "タグで探す",
        }
    }

    /// 見出しの下の 1 行の説明（何のための場所か）
    fn description(self) -> &'static str {
        match self {
            LibraryView::Home => "探す・続きを読む・共有された論文を見る、の入口です",
            LibraryView::Search => {
                "探したい研究を文章で書くと、AI が英語の検索キーワードを作って探します（日本語で書けます）。\
                 arXiv の URL・ID ならその論文を出します"
            }
            LibraryView::Later => "あとで読むために積んだ論文（後から積んだものが上）",
            LibraryView::Visited => "これまでに開いた論文（最後に開いた順）",
            LibraryView::Pdf => {
                "アップロードした PDF と、サイトから取ってきた論文の PDF。公開したもの以外は自分だけが見られます"
            }
            LibraryView::Shared => {
                "このサーバーの利用者が「全員に公開」した論文。公開した人と日付つき"
            }
            LibraryView::Tree => {
                "論文どうしを親子でつないで保存し、整理します（🌿 読み進めた道すじは保存しない別のものです）。\
                 自動サーチで関連論文を探し、AI の調査で概要を読みます"
            }
            LibraryView::Graph => "論文が引用している論文を点と線で見て、たどって広げます",
            LibraryView::Mine => {
                "共有せずに自分だけの一覧に登録した論文。タグ（説明つき）を付けて整理し、タグで絞れます"
            }
            LibraryView::Tags => {
                "自分のタグとその説明。タグを選ぶと、そのタグを付けた論文（マイライブラリと共有された論文）を出します"
            }
        }
    }

    /// サイドバー・スマホの切り替えの群（見出し）
    fn group(self) -> &'static str {
        match self {
            LibraryView::Home => "",
            LibraryView::Search => "探す",
            LibraryView::Mine
            | LibraryView::Later
            | LibraryView::Visited
            | LibraryView::Pdf
            | LibraryView::Shared => "マイ論文",
            LibraryView::Tree | LibraryView::Graph | LibraryView::Tags => "整理する",
        }
    }
}

/// ページの外（アプリ本体）に頼む描画。
pub trait PageHost {
    /// 検索欄（HTML の入力欄）を `rect` に重ね、重ねたら true
    fn overlay(&mut self, ui: &mut egui::Ui, rect: egui::Rect, text: &str, hint: &str) -> bool;
    /// 後で読むの一覧
    fn read_later(&mut self, ui: &mut egui::Ui);
    /// 管理者か（共有の取り消しを出す）
    fn is_admin(&self) -> bool;
    /// スマホの見出しの 💬（使えるときだけ出す）
    fn feedback_button(&mut self, ui: &mut egui::Ui);
}

/// PC のサイドバーの幅
const NAV_WIDTH: f32 = 196.0;

/// 項目の件数（無ければ None）。
fn view_count(this: &SharedRef, v: LibraryView) -> Option<usize> {
    let s = this.borrow();
    match v {
        LibraryView::Later => Some(s.read_later.items.len()),
        LibraryView::Visited => match &s.papers {
            PapersStatus::Loaded(r) => Some(r.papers.len()),
            _ => None,
        },
        LibraryView::Shared => Some(s.library.shares.iter().filter(|e| e.listed).count()),
        LibraryView::Tree => Some(s.library.nodes.len()),
        LibraryView::Mine => crate::mylib_view::count(),
        _ => None,
    }
}

/// PC の左のサイドバー（論文の置き場所を、作業の流れの群ごとに並べる）。
fn sidebar(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, view: LibraryView) {
    let ctx = ui.ctx().clone();
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.label(
        RichText::new("📚 論文ライブラリ")
            .size(16.0)
            .strong()
            .color(p.strong),
    );
    ui.add_space(2.0);
    if theme::subtle_button(ui, "← 読む画面に戻る")
        .on_hover_text("論文を読む画面に戻ります（Esc）")
        .clicked()
    {
        close(this, &ctx);
    }
    ui.add_space(6.0);
    let mut chosen = None;
    let mut group = "";
    for v in LibraryView::ALL {
        if v.group() != group {
            group = v.group();
            theme::nav_heading(ui, group);
        }
        if theme::nav_item(ui, v.icon(), v.label(), view_count(this, v), view == v)
            .on_hover_text(v.description())
            .clicked()
        {
            chosen = Some(v);
        }
    }
    if let Some(v) = chosen {
        set_view(this, &ctx, v);
    }
}

/// 見るものを切り替える（一覧は必要なら読み直す）。
pub fn set_view(this: &SharedRef, ctx: &egui::Context, v: LibraryView) {
    {
        let mut s = this.borrow_mut();
        s.library.view = v;
        match v {
            LibraryView::Later => s.read_later.stale = true,
            LibraryView::Visited | LibraryView::Home => s.papers_stale = true,
            LibraryView::Mine | LibraryView::Tags | LibraryView::Shared => {
                crate::mylib_view::mark_stale();
            }
            _ => {}
        }
    }
    if matches!(
        v,
        LibraryView::Shared | LibraryView::Home | LibraryView::Tags
    ) {
        refresh_shares(this, ctx);
    }
    ctx.request_repaint();
}

/// スマホの切り替え（折り返して全部見せる。横にはみ出さない）。
fn mobile_nav(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, view: LibraryView) {
    let ctx = ui.ctx().clone();
    let mut chosen = None;
    // 1 行に並べて横にスクロールする（折り返すと 4 行になり、一覧が画面の半分しか使えないため）
    let shown_id = egui::Id::unique("library-mobile-nav-shown");
    let scroll_to_selected = ctx.data(|d| d.get_temp::<LibraryView>(shown_id)) != Some(view);
    egui::ScrollArea::horizontal()
        .id_salt("library-mobile-nav")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for v in LibraryView::ALL {
                    let selected = v == view;
                    let label = match view_count(this, v).filter(|&n| n > 0) {
                        Some(n) => format!("{} {} {n}", v.icon(), v.label()),
                        None => format!("{} {}", v.icon(), v.label()),
                    };
                    let text = RichText::new(label).size(13.5).color(if selected {
                        p.on_accent
                    } else {
                        p.text
                    });
                    let button = egui::Button::new(text)
                        .fill(if selected { p.accent } else { p.card })
                        .stroke(egui::Stroke::new(1.0, p.card_stroke))
                        .corner_radius(egui::CornerRadius::same(16))
                        .min_size(egui::vec2(0.0, 36.0));
                    let resp = ui.add(button);
                    // 選んでいるものが見えるよう、切り替わったときだけ寄せる
                    if selected && scroll_to_selected {
                        resp.scroll_to_me(Some(egui::Align::Center));
                    }
                    if resp.clicked() && !selected {
                        chosen = Some(v);
                    }
                }
            });
        });
    ctx.data_mut(|d| d.insert_temp(shown_id, view));
    if let Some(v) = chosen {
        set_view(this, &ctx, v);
    }
}

/// AI 検索のキーワードごとの状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryState {
    Waiting,
    Running,
    /// 見つけた件数（ほかのキーワードと重ならない分）
    Done(usize),
    Failed(String),
}

/// 自動調査の状態（自動サーチ論文の結果はサーバーにも保存し、`AutoSuggestion` に入れる）。
#[derive(Debug, Clone)]
pub enum InvState {
    Running,
    Done(Investigation),
    Failed(String),
}

/// AI 検索で見つけた論文と、見つけたキーワード。
#[derive(Debug, Clone)]
pub struct Hit {
    pub item: SearchItem,
    pub query: String,
}

#[derive(Default)]
pub struct LibraryState {
    pub open: bool,
    pub view: LibraryView,
    loaded: bool,
    pub(crate) loading: bool,
    pub error: Option<String>,
    pub nodes: Vec<LibraryNode>,
    pub suggestions: Vec<AutoSuggestion>,
    /// 操作（ツリーへの追加など）の失敗
    pub notice: Option<String>,
    /// 検索した文章
    pub prompt: String,
    pub making_queries: bool,
    pub queries: Vec<(String, QueryState)>,
    pub hits: Vec<Hit>,
    pub search_error: Option<String>,
    /// 検索ごとに増える番号（古い応答を捨てる）
    search_seq: u64,
    /// 調査の状態。キーは [`inv_key`]
    pub investigations: HashMap<String, InvState>,
    /// 調査を順に進めている範囲（"" は AI 検索の結果、それ以外は自動サーチのもとの論文）
    investigating: HashSet<String>,
    /// 調査した関連度の高い順に並べる
    pub sort_by_relevance: bool,
    /// 自動サーチ中の論文
    auto_running: HashSet<String>,
    auto_errors: HashMap<String, String>,
    /// 畳んでいるツリーの論文
    collapsed: HashSet<String>,
    /// 選んだ論文（その枝の外を薄くする。#78）
    pub focus: Option<String>,
    /// 開いたときに検索欄にフォーカスを移す
    pub focus_input: bool,
    /// 引用グラフ
    pub graph: crate::citation_graph::GraphState,
    /// 検索先（arXiv か全分野）
    pub source: SearchSource,
    /// 共有された論文（全員に公開されているもの + 自分のリンクだけの共有）
    pub shares: Vec<SharedEntry>,
    shares_loading: bool,
    pub shares_loaded: bool,
    pub shares_error: Option<String>,
}

/// 調査の状態のキー（範囲 + 論文）。
fn inv_key(scope: &str, id: &str) -> String {
    format!("{scope}\u{1}{id}")
}

/// AI 検索の結果の範囲
const SEARCH_SCOPE: &str = "";

// ───────────── 操作 ─────────────

/// 起動時に論文ライブラリを開くか（このブラウザに保存。既定はオン）
const START_KEY: &str = "paper-reader.start-with-library";

pub fn start_with_library() -> bool {
    dom::load_bool(START_KEY, true)
}

pub fn set_start_with_library(on: bool) {
    dom::save_bool(START_KEY, on);
}

/// ログインして最初の画面: 設定どおり論文ライブラリを開く（1 度だけ、共有リンクを開いたあとに呼ぶ）。
/// 共有リンクで論文や PDF を開き始めていたら開かない。
pub fn open_on_start(this: &SharedRef, ctx: &egui::Context) {
    let from_link = !matches!(this.borrow().paper, crate::state::PaperStatus::Empty);
    if !from_link && start_with_library() {
        open(this, ctx);
    }
}

pub fn open(this: &SharedRef, ctx: &egui::Context) {
    let load = {
        let mut s = this.borrow_mut();
        s.library.open = true;
        s.library.focus_input = s.library.prompt.is_empty() && !dom::is_mobile();
        // 見た論文の一覧はいつも新しくする
        s.papers_stale = true;
        !s.library.loaded && !s.library.loading
    };
    dom::set_library_open(true);
    if load {
        refresh(this, ctx);
    }
    ctx.request_repaint();
}

pub fn close(this: &SharedRef, ctx: &egui::Context) {
    this.borrow_mut().library.open = false;
    dom::set_library_open(false);
    ctx.request_repaint();
}

pub fn refresh(this: &SharedRef, ctx: &egui::Context) {
    this.borrow_mut().library.loading = true;
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_library().await;
        {
            let mut s = this.borrow_mut();
            let l = &mut s.library;
            l.loading = false;
            match result {
                Ok(r) => {
                    l.loaded = true;
                    l.error = None;
                    l.nodes = r.nodes;
                    l.suggestions = r.suggestions;
                }
                Err(e) => l.error = Some(e),
            }
        }
        ctx.request_repaint();
    });
}

/// ライブラリを引用グラフで開き、`id` の論文を中心にする。
pub fn open_graph(this: &SharedRef, ctx: &egui::Context, id: &str, title: &str) {
    this.borrow_mut().library.view = LibraryView::Graph;
    open(this, ctx);
    crate::citation_graph::set_center(this, ctx, id, title);
}

/// 論文を開いて、読む画面に戻る（arXiv・bioRxiv・medRxiv・ChemRxiv）。
fn open_paper(this: &SharedRef, ctx: &egui::Context, id: &str) {
    close(this, ctx);
    state::open_paper(this, ctx, paper_reader_shared::paper_open_url(id));
}

/// 共有された論文を読み直す。
pub fn refresh_shares(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        if s.library.shares_loading {
            return;
        }
        s.library.shares_loading = true;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_shares().await;
        {
            let mut s = this.borrow_mut();
            let l = &mut s.library;
            l.shares_loading = false;
            l.shares_loaded = true;
            match result {
                Ok(r) => {
                    l.shares = r.items;
                    l.shares_error = None;
                }
                Err(e) => l.shares_error = Some(e),
            }
        }
        ctx.request_repaint();
    });
}

/// 論文・PDF を全員に公開する（同じものなら何もしないのと同じ）。
pub fn publish(this: &SharedRef, ctx: &egui::Context, req: SharePut) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::put_share(&req).await {
            Ok(()) => state::toast(
                &this,
                &ctx,
                format!(
                    "「{}」を全員に公開しました（論文ライブラリの「共有された論文」に並びます）",
                    req.title
                ),
                false,
            ),
            Err(e) => state::toast(&this, &ctx, format!("公開できませんでした: {e}"), true),
        }
        this.borrow_mut().library.shares_loaded = false;
        refresh_shares(&this, &ctx);
    });
}

/// 公開を取り消す。
pub fn unpublish(this: &SharedRef, ctx: &egui::Context, id: i64) {
    this.borrow_mut().library.shares.retain(|e| e.id != id);
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::delete_share(id).await {
            state::toast(
                &this,
                &ctx,
                format!("公開を取り消せませんでした: {e}"),
                true,
            );
        }
        refresh_shares(&this, &ctx);
    });
}

/// 共有された PDF を開く（自分の PDF に加えてから開く）。
fn open_shared_pdf(this: &SharedRef, ctx: &egui::Context, key: String) {
    close(this, ctx);
    state::open_shared_pdf(
        this,
        ctx,
        paper_reader_shared::share::PdfShareTarget { key, page: None },
    );
}

/// 検索結果の 1 件を見分けるキー（この画面で開けない論文は ID が空なので、リンクか題名で）。
fn item_key(item: &SearchItem) -> &str {
    if !item.id.is_empty() {
        &item.id
    } else if !item.link.is_empty() {
        &item.link
    } else {
        &item.title
    }
}

/// 文字数で切り詰める（… を付ける）。
fn clip(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

/// AI 検索: LLM に検索キーワードを作らせ、arXiv で 1 つずつ探して結果を足していく。
pub fn search(this: &SharedRef, ctx: &egui::Context, prompt: &str) {
    let prompt = paper_reader_shared::normalize_whitespace(prompt);
    if prompt.is_empty() {
        return;
    }
    // URL・arXiv ID: arXiv はその論文 1 本を結果に出し（AI のキーワード作りは飛ばす）、ほかの論文の URL はそのまま開く
    let kind = paper_reader_shared::library::classify_prompt(&prompt);
    if let paper_reader_shared::library::PromptKind::OpenUrl(url) = &kind {
        close(this, ctx);
        state::open_paper(this, ctx, url.clone());
        return;
    }
    let direct = matches!(kind, paper_reader_shared::library::PromptKind::Arxiv(_));
    let (seq, source) = {
        let mut s = this.borrow_mut();
        let l = &mut s.library;
        l.view = LibraryView::Search;
        l.search_seq += 1;
        l.prompt = prompt.clone();
        l.making_queries = true;
        l.queries.clear();
        l.hits.clear();
        l.search_error = None;
        l.investigations
            .retain(|k, _| !k.starts_with(&inv_key(SEARCH_SCOPE, "")));
        l.investigating.remove(SEARCH_SCOPE);
        (l.search_seq, l.source)
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = if direct {
            Ok(paper_reader_shared::library::QueriesResponse {
                queries: vec![prompt],
            })
        } else {
            crate::api::library_queries(&QueriesRequest { prompt }).await
        };
        let current = |this: &SharedRef| this.borrow().library.search_seq == seq;
        if !current(&this) {
            return;
        }
        let queries = {
            let mut s = this.borrow_mut();
            let l = &mut s.library;
            l.making_queries = false;
            match result {
                Ok(r) => {
                    l.queries = r
                        .queries
                        .iter()
                        .map(|q| (q.clone(), QueryState::Waiting))
                        .collect();
                    r.queries
                }
                Err(e) => {
                    l.search_error = Some(e);
                    Vec::new()
                }
            }
        };
        ctx.request_repaint();
        for (i, query) in queries.iter().enumerate() {
            if !current(&this) {
                return;
            }
            set_query_state(&this, i, QueryState::Running);
            ctx.request_repaint();
            let result = crate::api::fetch_search(query, 0, SearchSort::Relevance, source).await;
            if !current(&this) {
                return;
            }
            let state = match result {
                Ok(r) => {
                    let mut s = this.borrow_mut();
                    let hits = &mut s.library.hits;
                    let before = hits.len();
                    for item in r.items {
                        if !hits.iter().any(|h| item_key(&h.item) == item_key(&item)) {
                            hits.push(Hit {
                                item,
                                query: query.clone(),
                            });
                        }
                    }
                    QueryState::Done(hits.len() - before)
                }
                Err(e) => QueryState::Failed(e),
            };
            set_query_state(&this, i, state);
            ctx.request_repaint();
        }
    });
}

fn set_query_state(this: &SharedRef, i: usize, state: QueryState) {
    if let Some(q) = this.borrow_mut().library.queries.get_mut(i) {
        q.1 = state;
    }
}

/// 調べる 1 件。
pub(crate) struct InvJob {
    scope: String,
    item: SearchItem,
}

/// 関連度の高い（検索の順位が上の）論文から、まだ調べていないものを `INVESTIGATE_BATCH` 件調べる。
fn investigate_top(this: &SharedRef, ctx: &egui::Context, scope: &str) {
    let jobs: Vec<InvJob> = {
        let s = this.borrow();
        let l = &s.library;
        let items: Vec<&SearchItem> = if scope == SEARCH_SCOPE {
            l.hits.iter().map(|h| &h.item).collect()
        } else {
            l.suggestions
                .iter()
                .filter(|sg| sg.parent_id == scope && sg.investigation.is_none())
                .map(|sg| &sg.item)
                .collect()
        };
        items
            .into_iter()
            .filter(|it| !it.id.is_empty())
            .filter(|it| {
                !matches!(
                    l.investigations.get(&inv_key(scope, &it.id)),
                    Some(InvState::Running | InvState::Done(_))
                )
            })
            .take(INVESTIGATE_BATCH)
            .map(|it| InvJob {
                scope: scope.to_string(),
                item: it.clone(),
            })
            .collect()
    };
    run_investigations(this, ctx, jobs);
}

/// 調査を 1 件ずつ順に進める（LLM は 1 件ずつしか動かないため、まとめて送らない）。
fn run_investigations(this: &SharedRef, ctx: &egui::Context, jobs: Vec<InvJob>) {
    if jobs.is_empty() {
        return;
    }
    let seq = {
        let mut s = this.borrow_mut();
        let l = &mut s.library;
        for job in &jobs {
            l.investigations
                .insert(inv_key(&job.scope, &job.item.id), InvState::Running);
        }
        l.investigating.insert(jobs[0].scope.clone());
        l.search_seq
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let scope = jobs[0].scope.clone();
        for job in jobs {
            let key = inv_key(&job.scope, &job.item.id);
            let (topic, stale) = {
                let s = this.borrow();
                let l = &s.library;
                let stale = job.scope == SEARCH_SCOPE && l.search_seq != seq;
                (l.prompt.clone(), stale)
            };
            // 検索し直したら、前の検索の調査はやめる
            if stale {
                this.borrow_mut().library.investigations.remove(&key);
                continue;
            }
            let req = InvestigateRequest {
                item: job.item.clone(),
                topic: if job.scope == SEARCH_SCOPE {
                    topic
                } else {
                    String::new()
                },
                parent_id: (job.scope != SEARCH_SCOPE).then(|| job.scope.clone()),
            };
            let result = crate::api::library_investigate(&req).await;
            {
                let mut s = this.borrow_mut();
                let l = &mut s.library;
                match result {
                    Ok(r) => {
                        if job.scope != SEARCH_SCOPE
                            && let Some(sg) = l
                                .suggestions
                                .iter_mut()
                                .find(|sg| sg.parent_id == job.scope && sg.item.id == job.item.id)
                        {
                            sg.investigation = Some(r.clone());
                        }
                        l.investigations.insert(key, InvState::Done(r));
                    }
                    Err(e) => {
                        l.investigations.insert(key, InvState::Failed(e));
                    }
                }
            }
            ctx.request_repaint();
        }
        this.borrow_mut().library.investigating.remove(&scope);
        ctx.request_repaint();
    });
}

/// ツリーに入れる・親を変える。
fn put_node(this: &SharedRef, ctx: &egui::Context, req: LibraryPut) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::put_library(&req).await {
            Ok(()) => {
                let mut s = this.borrow_mut();
                let l = &mut s.library;
                l.notice = None;
                // 新しい親は開いておく（入れた論文が見えるように）
                if let Some(p) = &req.parent_id {
                    l.collapsed.remove(p);
                }
            }
            Err(e) => this.borrow_mut().library.notice = Some(e),
        }
        refresh(&this, &ctx);
    });
}

fn remove_node(this: &SharedRef, ctx: &egui::Context, id: String) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::delete_library(&id).await {
            Ok(()) => this.borrow_mut().library.notice = None,
            Err(e) => this.borrow_mut().library.notice = Some(e),
        }
        refresh(&this, &ctx);
    });
}

fn auto_search(this: &SharedRef, ctx: &egui::Context, id: String) {
    {
        let mut s = this.borrow_mut();
        let l = &mut s.library;
        if !l.auto_running.insert(id.clone()) {
            return;
        }
        l.auto_errors.remove(&id);
        l.collapsed.remove(&id);
    }
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::library_auto_search(&AutoSearchRequest {
            paper_id: id.clone(),
        })
        .await;
        {
            let mut s = this.borrow_mut();
            let l = &mut s.library;
            l.auto_running.remove(&id);
            match result {
                Ok(r) => {
                    l.suggestions.retain(|sg| sg.parent_id != id);
                    l.suggestions.extend(r.suggestions);
                    if r.queries.is_empty() {
                        l.auto_errors
                            .insert(id.clone(), "関連論文が見つかりませんでした".into());
                    }
                    l.investigations.retain(|k, v| {
                        !(k.starts_with(&inv_key(&id, "")) && matches!(v, InvState::Failed(_)))
                    });
                }
                Err(e) => {
                    l.auto_errors.insert(id.clone(), e);
                }
            }
        }
        ctx.request_repaint();
    });
}

// ───────────── 画面 ─────────────

/// 1 件の論文に対する操作。
pub(crate) enum Action {
    Open(String),
    Investigate(InvJob),
    AddLater(ReadLaterPut),
    /// ツリーに入れる（親）
    AddToTree(LibraryPut),
    Remove(String),
    AutoSearch(String),
    InvestigateTop(String),
    ToggleCollapse(String),
    /// 引用グラフの中心にする（ID, 題名）
    ShowGraph(String, String),
    /// ツリーを Markdown でクリップボードに入れる（共有）
    CopyTree,
    /// 論文ツリーを PNG で保存する（#78）
    SaveTreePng,
    /// 読み進めた道すじを PNG で保存する（#78）
    SaveTrailPng,
    /// 論文を選んで、その枝の外を薄くする（None でやめる。#78）
    Focus(Option<String>),
    /// 全員に公開する
    Publish(SharePut),
    /// 公開を取り消す
    Unpublish(i64),
    /// 共有された PDF を開く（共有キー）
    OpenSharedPdf(String),
    /// 見るものを切り替える
    SetView(LibraryView),
    /// 例の文章で探す
    SearchExample(&'static str),
    /// 読み進めた道すじの論文へ移る（#72）
    TrailJump(usize),
}

/// 検索の例（ホームで押すとそのまま探す）
const EXAMPLES: [&str; 3] = [
    "脚ロボットの強化学習",
    "言語指示でロボットアームを動かす",
    "拡散モデルで動作計画",
];

/// 全画面のページ。
pub fn page(this: &SharedRef, ui: &mut egui::Ui, host: &mut dyn PageHost) {
    let p = theme::palette(ui.ctx());
    let ctx = ui.ctx().clone();
    let mobile = dom::is_mobile();

    let (view, tree_count, loading) = {
        let s = this.borrow();
        (s.library.view, s.library.nodes.len(), s.library.loading)
    };
    if !this.borrow().library.shares_loaded {
        refresh_shares(this, &ctx);
    }
    if mobile {
        // スマホは幅が足りないので、見出しと折り返す切り替えにする（横にはみ出さない）
        ui.horizontal(|ui| {
            if theme::subtle_button(ui, "← 戻る")
                .on_hover_text("論文を読む画面に戻ります")
                .clicked()
            {
                close(this, &ctx);
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new("📚 論文ライブラリ")
                    .size(16.0)
                    .strong()
                    .color(p.strong),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                host.feedback_button(ui);
            });
        });
        ui.add_space(6.0);
        mobile_nav(this, ui, &p, view);
        ui.add_space(6.0);
    } else {
        // PC は左のサイドバーで見るものを選び、右に一覧・詳しい情報を出す
        egui::Panel::left("library-nav")
            .resizable(false)
            .exact_size(NAV_WIDTH)
            .show_separator_line(true)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 14,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| sidebar(this, ui, &p, view));
    }
    let view = this.borrow().library.view;
    // 見出し（現在地）と 1 行の説明。スマホは上の切り替えで今の場所が分かるので、見出しは出さず説明だけにする
    if mobile {
        ui.label(RichText::new(view.description()).size(12.0).color(p.weak));
        ui.add_space(6.0);
    } else {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("論文ライブラリ ›").size(13.0).color(p.weak));
            ui.label(
                RichText::new(format!("{} {}", view.icon(), view.label()))
                    .size(19.0)
                    .strong()
                    .color(p.strong),
            );
        });
        ui.label(RichText::new(view.description()).size(12.5).color(p.weak));
        ui.add_space(10.0);
    }
    let (error, notice) = {
        let s = this.borrow();
        (s.library.error.clone(), s.library.notice.clone())
    };
    for msg in [error, notice].into_iter().flatten() {
        crate::app::notice(ui, &p, &msg);
        ui.add_space(6.0);
    }
    if loading && tree_count == 0 && view == LibraryView::Tree {
        ui.spinner();
    }

    // 検索欄はスクロールの外に置く（入力中に動かないように）
    if matches!(view, LibraryView::Search | LibraryView::Home) {
        prompt_bar(this, ui, &p, host);
        ui.add_space(8.0);
    }

    let mut actions = Vec::new();
    if view == LibraryView::Graph {
        // グラフはドラッグで動かすので、スクロールの外に置き、詳しい情報だけ下でスクロールする
        crate::citation_graph::header(this, ui, &p);
        ui.add_space(6.0);
        let height = (ui.available_height() * if mobile { 0.55 } else { 0.62 }).max(240.0);
        crate::citation_graph::canvas(this, ui, &p, height);
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt("library_graph_details")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(MAX_CONTENT_WIDTH));
                crate::citation_graph::details(this, ui, &p, &mut actions);
                ui.add_space(24.0);
            });
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("library_scroll", view as u8))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width().min(MAX_CONTENT_WIDTH);
                ui.set_max_width(width);
                match view {
                    LibraryView::Home => home_view(this, ui, &p, &mut actions),
                    LibraryView::Search => search_view(this, ui, &p, &mut actions),
                    LibraryView::Later => host.read_later(ui),
                    LibraryView::Pdf => crate::pdf_view::list_ui(this, ui, &p),
                    LibraryView::Shared => shared_view(this, ui, &p, host.is_admin(), &mut actions),
                    LibraryView::Tree => tree_view(this, ui, &p, &mut actions),
                    LibraryView::Visited => visited_view(this, ui, &p, &mut actions),
                    LibraryView::Graph => {}
                    LibraryView::Mine => crate::mylib_view::mine_view(this, ui, &p),
                    LibraryView::Tags => crate::mylib_view::tags_view(this, ui, &p),
                }
                ui.add_space(24.0);
            });
    }

    for action in actions {
        match action {
            Action::Open(id) => open_paper(this, &ctx, &id),
            Action::Investigate(job) => run_investigations(this, &ctx, vec![job]),
            Action::AddLater(req) => state::add_read_later(this, &ctx, req),
            Action::AddToTree(req) => put_node(this, &ctx, req),
            Action::Remove(id) => remove_node(this, &ctx, id),
            Action::AutoSearch(id) => auto_search(this, &ctx, id),
            Action::CopyTree => state::copy_library_tree(this, &ctx),
            Action::SaveTreePng => save_tree_png(this),
            Action::SaveTrailPng => {
                let mut s = this.borrow_mut();
                let lines = paper_reader_shared::tree_image::trail_lines(&s.trail);
                s.share_message = Some(save_png("🌿 読み進めた道すじ", &lines, "reading-trail"));
            }
            Action::Focus(id) => this.borrow_mut().library.focus = id,
            Action::InvestigateTop(scope) => investigate_top(this, &ctx, &scope),
            Action::ShowGraph(id, title) => {
                this.borrow_mut().library.view = LibraryView::Graph;
                crate::citation_graph::set_center(this, &ctx, &id, &title);
            }
            Action::ToggleCollapse(id) => {
                let mut s = this.borrow_mut();
                let c = &mut s.library.collapsed;
                if !c.remove(&id) {
                    c.insert(id);
                }
            }
            Action::Publish(req) => publish(this, &ctx, req),
            Action::Unpublish(id) => unpublish(this, &ctx, id),
            Action::OpenSharedPdf(key) => open_shared_pdf(this, &ctx, key),
            Action::SetView(v) => set_view(this, &ctx, v),
            Action::TrailJump(i) => state::trail_jump(this, &ctx, i),
            Action::SearchExample(text) => {
                crate::search_input::set_value(crate::search_input::Field::Library, text);
                search(this, &ctx, text);
            }
        }
    }
}

fn prompt_bar(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, host: &mut dyn PageHost) {
    use crate::search_input::Field;
    let text = crate::search_input::value(Field::Library);
    let (busy, mut source, openalex) = {
        let s = this.borrow();
        let openalex = matches!(&s.health, state::HealthStatus::Ok(h) if h.openalex);
        (s.library.making_queries, s.library.source, openalex)
    };
    let mut submit = crate::search_input::take_submitted(Field::Library) && !text.trim().is_empty();
    ui.horizontal(|ui| {
        let button_width = 72.0;
        let width = ui.available_width().min(MAX_CONTENT_WIDTH) - button_width - 8.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 36.0), egui::Sense::hover());
        let hint = if dom::is_mobile() {
            PROMPT_HINT_SHORT
        } else {
            PROMPT_HINT
        };
        let placed = host.overlay(ui, rect, &text, hint);
        if placed && std::mem::take(&mut this.borrow_mut().library.focus_input) {
            crate::search_input::focus(Field::Library);
        }
        ui.scope(|ui| {
            ui.set_min_size(egui::vec2(button_width, 36.0));
            let hint = if text.trim().is_empty() {
                "文章を入れると押せます"
            } else {
                "LLM が文章から検索キーワードを作って探します"
            };
            if theme::primary_button(ui, "🔎 探す", !text.trim().is_empty() && !busy)
                .on_hover_text(hint)
                .on_disabled_hover_text(hint)
                .clicked()
            {
                submit = true;
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("探す先:").size(13.0).color(p.text));
        let mut options = vec![(SearchSource::Arxiv, "arXiv")];
        if openalex {
            options.push((SearchSource::Openalex, "全分野（bioRxiv・学術誌も）"));
        }
        if options.len() > 1 && theme::segmented(ui, &mut source, &options) {
            this.borrow_mut().library.source = source;
        } else if options.len() == 1 {
            ui.label(RichText::new("arXiv").size(13.0).color(p.text));
        }
        if text.trim().is_empty() {
            ui.label(
                RichText::new("文章を入れると「探す」を押せます")
                    .size(12.5)
                    .color(p.weak),
            );
        }
    });
    if submit && !busy {
        search(this, ui.ctx(), &text);
    }
}

/// ホーム: 例・はじめての案内と、続きから・後で読む・共有された論文の先頭。
fn home_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    if this.borrow().papers_stale || matches!(this.borrow().papers, PapersStatus::NotLoaded) {
        state::refresh_papers(this, &ctx);
    }
    if this.borrow().read_later.stale {
        state::refresh_read_later(this, &ctx);
    }
    let s = this.borrow();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("例で探す:").size(13.0).color(p.weak));
        for ex in EXAMPLES {
            let button = egui::Button::new(RichText::new(ex).size(13.0).color(p.accent))
                .fill(p.accent_soft)
                .corner_radius(egui::CornerRadius::same(14))
                .min_size(egui::vec2(0.0, 28.0));
            if ui.add(button).on_hover_text("この文章で探します").clicked() {
                actions.push(Action::SearchExample(ex));
            }
        }
    });
    ui.add_space(10.0);
    let visited: Vec<&paper_reader_shared::RecentPaper> = match &s.papers {
        PapersStatus::Loaded(r) => r.papers.iter().take(3).collect(),
        _ => Vec::new(),
    };
    if s.features.guided || visited.is_empty() {
        theme::card(ui, |ui| {
            ui.label(
                RichText::new("はじめての方へ: 3 つの手順で読めます")
                    .size(14.5)
                    .strong()
                    .color(p.strong),
            );
            for (n, text) in [
                ("①", "探す: 上の欄に、読みたい研究を日本語で書いて「探す」"),
                (
                    "②",
                    "読む: 論文を開き、分からない単語をダブルクリック → 辞書。英文を選ぶ → 和訳と文の構造",
                ),
                (
                    "③",
                    "集める: 「＋ 後で読む」で積み、論文ツリーで論文どうしを整理",
                ),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(n).size(14.0).strong().color(p.accent));
                    ui.label(RichText::new(text).size(13.5).color(p.text));
                });
            }
        });
        ui.add_space(10.0);
    }
    let section = |ui: &mut egui::Ui, title: &str, view: LibraryView, actions: &mut Vec<Action>| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            theme::section_title(ui, title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(RichText::new("すべて見る →").size(13.0)).frame(false))
                    .clicked()
                {
                    actions.push(Action::SetView(view));
                }
            });
        });
        ui.add_space(4.0);
    };
    let row = |ui: &mut egui::Ui,
               title: &str,
               meta: String,
               action: Option<Action>,
               actions: &mut Vec<Action>| {
        theme::card(ui, |ui| {
            let r = ui
                .add(
                    egui::Label::new(RichText::new(title).size(14.0).strong().color(p.strong))
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.label(RichText::new(meta).size(12.5).color(p.text));
            if r.clicked()
                && let Some(a) = action
            {
                actions.push(a);
            }
        });
        ui.add_space(4.0);
    };

    section(ui, "🕘 続きから", LibraryView::Visited, actions);
    if visited.is_empty() {
        ui.label(
            RichText::new("まだ論文を開いていません")
                .size(13.0)
                .color(p.weak),
        );
    }
    for paper in &visited {
        let mut meta = crate::app::format_time(paper.last_opened_at);
        if paper.bookmarked {
            meta.push_str("・📌 付箋の位置から");
        }
        let action = paper_reader_shared::pdf::pdf_id_of(&paper.id)
            .is_none()
            .then(|| Action::Open(paper.id.clone()));
        row(ui, &paper.title, meta, action, actions);
    }
    ui.add_space(8.0);

    section(
        ui,
        &format!("📥 後で読む（{}）", s.read_later.items.len()),
        LibraryView::Later,
        actions,
    );
    if s.read_later.items.is_empty() {
        ui.label(
            RichText::new("検索結果の「＋ 後で読む」で積めます")
                .size(13.0)
                .color(p.weak),
        );
    }
    for item in s.read_later.items.iter().take(3) {
        row(
            ui,
            &item.title,
            crate::app::authors_line(&item.authors),
            Some(Action::Open(item.id.clone())),
            actions,
        );
    }
    ui.add_space(8.0);

    let shared: Vec<&SharedEntry> = s
        .library
        .shares
        .iter()
        .filter(|e| e.listed)
        .take(3)
        .collect();
    section(ui, "👥 新しく共有された論文", LibraryView::Shared, actions);
    if shared.is_empty() {
        ui.label(
            RichText::new("論文を開いて 🔗 →「全員に公開」で、ほかの人に知らせられます")
                .size(13.0)
                .color(p.weak),
        );
    }
    for e in shared {
        let meta = format!(
            "{} さん・{}",
            e.owner,
            crate::app::format_time(e.created_at)
        );
        row(ui, &e.title, meta, Some(open_shared_action(e)), actions);
    }
}

fn open_shared_action(e: &SharedEntry) -> Action {
    match e.kind {
        PublishKind::Paper => Action::Open(e.ref_id.clone()),
        PublishKind::Pdf => Action::OpenSharedPdf(e.ref_id.clone()),
    }
}

/// 共有された論文の一覧。
fn shared_view(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    admin: bool,
    actions: &mut Vec<Action>,
) {
    let s = this.borrow();
    let l = &s.library;
    if let Some(e) = &l.shares_error {
        crate::app::notice(ui, p, e);
        ui.add_space(6.0);
    }
    let listed: Vec<&SharedEntry> = l.shares.iter().filter(|e| e.listed).collect();
    if listed.is_empty() {
        if l.shares_loading {
            ui.spinner();
        } else {
            ui.label(
                RichText::new(
                    "まだ共有された論文はありません。論文を開いて 🔗 →「全員に公開」を選ぶと、ここに並びます。",
                )
                .color(p.text),
            );
        }
        return;
    }
    ui.label(
        RichText::new(
            "公開を取り消しても、すでに開いた人の手元の論文・PDF は消えません（取り消した後は新しく開けなくなります）",
        )
        .size(12.5)
        .color(p.text),
    );
    ui.add_space(6.0);
    for e in listed {
        theme::card(ui, |ui| {
            let title = ui
                .add(
                    egui::Label::new(RichText::new(&e.title).size(15.0).strong().color(p.strong))
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if title.clicked() {
                actions.push(open_shared_action(e));
            }
            if !e.authors.is_empty() {
                ui.label(
                    RichText::new(crate::app::authors_line(&e.authors))
                        .size(12.5)
                        .color(p.text),
                );
            }
            ui.horizontal_wrapped(|ui| {
                let kind = match e.kind {
                    PublishKind::Paper => paper_reader_shared::paper_source_name(&e.ref_id),
                    PublishKind::Pdf => "PDF",
                };
                theme::chip(ui, kind, p.accent, p.accent_soft);
                ui.label(
                    RichText::new(format!(
                        "{} さんが公開・{}",
                        e.owner,
                        crate::app::format_time(e.created_at)
                    ))
                    .size(12.5)
                    .color(p.text),
                );
            });
            if !e.note.is_empty() {
                ui.label(
                    RichText::new(format!("💬 {}", e.note))
                        .size(13.5)
                        .color(p.text),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if theme::primary_button(ui, "読む", true).clicked() {
                    actions.push(open_shared_action(e));
                }
                if e.kind == PublishKind::Paper
                    && !s.read_later.contains(&e.ref_id)
                    && theme::subtle_button(ui, "＋ 後で読む").clicked()
                {
                    actions.push(Action::AddLater(ReadLaterPut {
                        paper_id: e.ref_id.clone(),
                        title: e.title.clone(),
                        authors: e.authors.clone(),
                    }));
                }
                if e.kind == PublishKind::Paper {
                    crate::mylib_view::mine_button(ui, p, &e.ref_id, &e.title, &e.authors);
                }
                if (e.mine || admin)
                    && theme::confirm_delete_button(
                        ui,
                        ("unpublish", e.id),
                        if e.mine {
                            "公開を取り消す"
                        } else {
                            "公開を取り消す（管理者）"
                        },
                        "一覧から外し、新しく開けないようにします。",
                        true,
                    )
                {
                    actions.push(Action::Unpublish(e.id));
                }
            });
            // 自分のタグ（#73。共有しても自分にだけ見える）
            crate::mylib_view::tag_row(ui, p, &crate::mylib_view::share_key(e));
        });
        ui.add_space(6.0);
    }
}

fn search_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let s = this.borrow();
    let l = &s.library;
    if let Some(e) = &l.search_error {
        crate::app::notice(ui, p, e);
        ui.add_space(6.0);
    }
    if l.prompt.is_empty() {
        ui.label(
            RichText::new(
                "見つけた論文は「読む」で開き、「＋ 後で読む」で積み、「論文ツリー」で論文どうしの親子に整理できます。\
                 「AI が上位を読む」を押すと、LLM が上位の論文の概要を読んで関連度と要点をまとめます。",
            )
            .color(p.text),
        );
        return;
    }
    if l.making_queries {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("① LLM が英語の検索キーワードを考えています…").color(p.text));
        });
    }
    if !l.queries.is_empty() {
        let total = l.queries.len();
        let done = l
            .queries
            .iter()
            .filter(|(_, st)| matches!(st, QueryState::Done(_) | QueryState::Failed(_)))
            .count();
        let running = l
            .queries
            .iter()
            .position(|(_, st)| matches!(st, QueryState::Running));
        ui.horizontal_wrapped(|ui| {
            if let Some(i) = running {
                ui.spinner();
                ui.label(
                    RichText::new(format!(
                        "② キーワード {}/{total} で {} を検索中…",
                        i + 1,
                        l.source.label()
                    ))
                    .size(13.0)
                    .color(p.text),
                );
            } else if done == total {
                // URL・arXiv ID で探したときは、キーワードではなくその論文を引いた
                let direct = matches!(
                    paper_reader_shared::library::classify_prompt(&l.prompt),
                    paper_reader_shared::library::PromptKind::Arxiv(_)
                );
                let text = if direct {
                    "URL・arXiv ID の論文を arXiv で引きました".to_string()
                } else {
                    format!(
                        "{total} 個のキーワードで {} を検索しました",
                        l.source.label()
                    )
                };
                ui.label(RichText::new(text).size(13.0).color(p.text));
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (q, st) in &l.queries {
                let short = clip(q, 32);
                let label = match st {
                    QueryState::Waiting => format!("{short}・待ち"),
                    QueryState::Running => format!("{short}・検索中"),
                    QueryState::Done(n) => format!("{short}・新しく {n} 件"),
                    QueryState::Failed(_) => format!("{short}・失敗"),
                };
                let (fg, bg) = match st {
                    QueryState::Failed(_) => (p.error, p.error_soft),
                    _ => (p.accent, p.accent_soft),
                };
                let chip = theme::chip(ui, &label, fg, bg);
                match st {
                    QueryState::Failed(e) => {
                        chip.on_hover_text(e);
                    }
                    _ if short != *q => {
                        chip.on_hover_text(q);
                    }
                    _ => {}
                }
            }
        });
        ui.add_space(6.0);
    }
    if l.hits.is_empty() {
        let searching = l.making_queries
            || l.queries
                .iter()
                .any(|(_, st)| matches!(st, QueryState::Waiting | QueryState::Running));
        if !searching && l.search_error.is_none() {
            ui.label(
                RichText::new(
                    "見つかりませんでした。言い方を変えるか、探す先を「全分野」にしてみてください。",
                )
                .color(p.text),
            );
        }
        return;
    }

    let running = l.investigating.contains(SEARCH_SCOPE);
    let mut sort = l.sort_by_relevance;
    let any_investigated = l
        .investigations
        .iter()
        .any(|(k, v)| k.starts_with(&inv_key(SEARCH_SCOPE, "")) && matches!(v, InvState::Done(_)));
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("{} 件", l.hits.len()))
                .size(14.0)
                .strong()
                .color(p.strong),
        );
        if investigate_button(ui, running) {
            actions.push(Action::InvestigateTop(SEARCH_SCOPE.to_string()));
        }
        if any_investigated {
            let mut order = if sort { 1u8 } else { 0 };
            if theme::segmented(ui, &mut order, &[(0, "見つけた順"), (1, "AI の関連度順")])
            {
                sort = order == 1;
            }
        }
    });
    ui.add_space(6.0);

    let tree_ids: HashSet<&str> = l.nodes.iter().map(|n| n.paper_id.as_str()).collect();
    let later: HashSet<&str> = s.read_later.items.iter().map(|i| i.id.as_str()).collect();
    let mut order: Vec<usize> = (0..l.hits.len()).collect();
    if sort {
        let rel = |i: &usize| match l
            .investigations
            .get(&inv_key(SEARCH_SCOPE, &l.hits[*i].item.id))
        {
            Some(InvState::Done(r)) => r.relevance,
            _ => 0,
        };
        order.sort_by_key(|i| std::cmp::Reverse(rel(i)));
    }
    for i in order {
        let hit = &l.hits[i];
        let inv = l.investigations.get(&inv_key(SEARCH_SCOPE, &hit.item.id));
        paper_card(
            ui,
            p,
            &hit.item,
            Some(&hit.query),
            inv,
            CardCtx {
                scope: SEARCH_SCOPE,
                in_tree: tree_ids.contains(hit.item.id.as_str()),
                later: later.contains(hit.item.id.as_str()),
                nodes: &l.nodes,
                default_parent: None,
            },
            actions,
        );
        ui.add_space(6.0);
    }
    drop(s);
    if sort != this.borrow().library.sort_by_relevance {
        this.borrow_mut().library.sort_by_relevance = sort;
    }
}

fn investigate_button(ui: &mut egui::Ui, running: bool) -> bool {
    if running {
        ui.spinner();
        ui.label(RichText::new("AI が読んでいます…").size(13.0));
        return false;
    }
    theme::subtle_button(ui, &format!("🔬 AI が上位 {INVESTIGATE_BATCH} 件を読む"))
        .on_hover_text("LLM が論文の概要（abstract）を読み、関連度（★）・要点・関連の理由をまとめます。押すたびに次の論文を読みます")
        .clicked()
}

/// 論文カードの表示に要る周りの情報。
struct CardCtx<'a> {
    /// 調査の範囲（AI 検索の結果は ""、自動サーチ論文はもとの論文）
    scope: &'a str,
    in_tree: bool,
    later: bool,
    nodes: &'a [LibraryNode],
    /// 「ツリーに追加」の既定の親（自動サーチ論文は、もとの論文の下）
    default_parent: Option<&'a LibraryNode>,
}

fn paper_card(
    ui: &mut egui::Ui,
    p: &Palette,
    item: &SearchItem,
    query: Option<&str>,
    inv: Option<&InvState>,
    c: CardCtx<'_>,
    actions: &mut Vec<Action>,
) {
    let openable = !item.id.is_empty();
    theme::card(ui, |ui| {
        let mut title = ui
            .add(
                egui::Label::new(
                    RichText::new(&item.title)
                        .size(15.0)
                        .strong()
                        .color(p.strong),
                )
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if let Some(q) = query {
            title = title.on_hover_text(format!("キーワード「{q}」で見つけました"));
        }
        if title.clicked() {
            if openable {
                actions.push(Action::Open(item.id.clone()));
            } else if !item.link.is_empty() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&item.link));
            }
        }
        // 著者・年・掲載先を 1 行に
        let year: String = item.published.chars().take(4).collect();
        let mut meta = vec![crate::app::authors_line(&item.authors)];
        if !year.is_empty() {
            meta.push(year);
        }
        let venue = if item.venue.is_empty() {
            "arXiv"
        } else {
            item.venue.as_str()
        };
        meta.push(venue.to_string());
        ui.label(RichText::new(meta.join("・")).size(12.5).color(p.text));
        if !item.primary_category.is_empty() || !openable {
            ui.horizontal_wrapped(|ui| {
                if !item.primary_category.is_empty() {
                    theme::chip(ui, &item.primary_category, p.accent, p.accent_soft);
                }
                if !openable {
                    theme::chip(ui, "この画面では開けません（外部のページ）", p.weak, p.card);
                }
            });
        }
        let job = || InvJob {
            scope: c.scope.to_string(),
            item: item.clone(),
        };
        match inv {
            Some(InvState::Done(r)) => investigation_view(ui, p, r),
            Some(InvState::Running) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("AI が読む順番を待っています・読んでいます…")
                            .size(12.5)
                            .color(p.text),
                    );
                });
            }
            Some(InvState::Failed(e)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("AI が読めませんでした: {e}"))
                            .size(12.5)
                            .color(p.error),
                    );
                    if theme::subtle_button(ui, "再試行").clicked() {
                        actions.push(Action::Investigate(job()));
                    }
                });
            }
            None => {}
        }
        // 概要は先頭を見せ、続きは開いて読む（研究者が判断に使うため）
        if !item.summary.is_empty() {
            // 240 文字目の位置だけ探す（毎フレーム全体を数えない）
            if item.summary.len() > 240 && item.summary.char_indices().nth(240).is_some() {
                let id = ui.make_persistent_id(("lib_abstract", c.scope, item_key(item)));
                let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                let text = if open {
                    item.summary.clone()
                } else {
                    clip(&item.summary, 240)
                };
                ui.label(RichText::new(text).size(13.5).color(p.text));
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if open {
                                "概要を閉じる"
                            } else {
                                "概要をすべて読む"
                            })
                            .size(12.5)
                            .color(p.accent),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    open = !open;
                    ui.ctx().data_mut(|d| d.insert_temp(id, open));
                }
            } else {
                ui.label(RichText::new(&item.summary).size(13.5).color(p.text));
            }
        }
        ui.horizontal_wrapped(|ui| {
            if openable {
                if theme::primary_button(ui, "読む", true).clicked() {
                    actions.push(Action::Open(item.id.clone()));
                }
            } else if !item.link.is_empty() {
                ui.hyperlink_to(RichText::new("外部のページで開く ↗").size(13.0), &item.link);
            }
            if openable && !c.later && theme::subtle_button(ui, "＋ 後で読む").clicked() {
                actions.push(Action::AddLater(ReadLaterPut {
                    paper_id: item.id.clone(),
                    title: item.title.clone(),
                    authors: item.authors.clone(),
                }));
            } else if c.later {
                theme::chip(ui, "後で読むにあり", p.ok, p.ok.gamma_multiply(0.15));
            }
            if openable {
                crate::mylib_view::mine_button(ui, p, &item.id, &item.title, &item.authors);
            }
            if openable {
                if c.in_tree {
                    theme::chip(ui, "論文ツリーにあり", p.ok, p.ok.gamma_multiply(0.15));
                } else {
                    if let Some(parent) = c.default_parent
                        && theme::subtle_button(ui, "＋ この論文の下に追加")
                            .on_hover_text(format!("「{}」の子にします", parent.title))
                            .clicked()
                    {
                        actions.push(Action::AddToTree(put_from_item(
                            item,
                            Some(&parent.paper_id),
                        )));
                    }
                    if let Some(parent) =
                        add_menu(ui, "🌳 論文ツリーへ ▾", c.nodes, &HashSet::new())
                    {
                        actions.push(Action::AddToTree(put_from_item(item, parent.as_deref())));
                    }
                }
            }
            // あまり使わない操作は「…」にまとめる
            ui.menu_button(RichText::new("…").size(15.0), |ui| {
                ui.set_min_width(220.0);
                if openable
                    && inv.is_none()
                    && ui
                        .button("🔬 AI がこの論文を読む")
                        .on_hover_text("LLM が概要を読んで関連度と要点をまとめます")
                        .clicked()
                {
                    actions.push(Action::Investigate(job()));
                    ui.close();
                }
                if openable
                    && ui
                        .button("👥 全員に公開")
                        .on_hover_text("このサーバーの利用者の「共有された論文」に並べます")
                        .clicked()
                {
                    actions.push(Action::Publish(SharePut {
                        kind: PublishKind::Paper,
                        ref_id: item.id.clone(),
                        title: item.title.clone(),
                        authors: item.authors.clone(),
                        note: String::new(),
                        listed: true,
                    }));
                    ui.close();
                }
                if !item.link.is_empty() {
                    ui.hyperlink_to(format!("{venue} のページ ↗"), &item.link);
                }
            });
        });
    });
}

fn put_from_item(item: &SearchItem, parent: Option<&str>) -> LibraryPut {
    LibraryPut {
        paper_id: item.id.clone(),
        parent_id: parent.map(str::to_string),
        title: item.title.clone(),
        authors: item.authors.clone(),
        summary: item.summary.clone(),
    }
}

fn investigation_view(ui: &mut egui::Ui, p: &Palette, r: &Investigation) {
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let stars: String = (1..=5)
                .map(|i| if i <= r.relevance { '★' } else { '☆' })
                .collect();
            ui.label(
                RichText::new(format!("関連度 {stars}（AI の調査）"))
                    .size(12.5)
                    .strong()
                    .color(p.accent),
            );
            ui.label(RichText::new(&r.points).size(13.5).color(p.text));
            if !r.reason.is_empty() {
                ui.label(
                    RichText::new(format!("関連: {}", r.reason))
                        .size(12.5)
                        .color(p.weak),
                );
            }
        });
}

/// 「ツリーに追加」「親を変える」のメニュー。選んだら Some(親)（いちばん上なら Some(None)）。
/// `exclude` の論文は親の候補に出さない（自分とその下の論文）。
pub(crate) fn add_menu(
    ui: &mut egui::Ui,
    label: &str,
    nodes: &[LibraryNode],
    exclude: &HashSet<String>,
) -> Option<Option<String>> {
    let mut chosen = None;
    ui.menu_button(label, |ui| {
        ui.set_max_width(360.0);
        if ui.button("いちばん上（親なし）").clicked() {
            chosen = Some(None);
        }
        let order = tree_order(nodes);
        if !order.is_empty() {
            ui.separator();
            ui.label(RichText::new("この論文の下に:").size(12.0));
        }
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for (i, depth) in order {
                    let n = &nodes[i];
                    if exclude.contains(&n.paper_id) {
                        continue;
                    }
                    let title: String = n.title.chars().take(60).collect();
                    let label = format!("{}{}", "　".repeat(depth), title);
                    if ui.button(label).clicked() {
                        chosen = Some(Some(n.paper_id.clone()));
                    }
                }
            });
    });
    chosen
}

/// 論文ツリーを PNG で保存する（選んでいれば、その枝の外を薄くした図で）。
fn save_tree_png(this: &SharedRef) {
    let mut s = this.borrow_mut();
    let lines = paper_reader_shared::tree_image::library_lines(
        &s.library.nodes,
        s.library.focus.as_deref(),
    );
    s.share_message = Some(save_png("🌳 論文ツリー", &lines, "paper-tree"));
}

/// 画像にして保存し、結果の文を返す（成功したか, 文）。
fn save_png(
    heading: &str,
    lines: &[paper_reader_shared::tree_image::Line],
    kind: &str,
) -> (bool, String) {
    let name = paper_reader_shared::tree_image::file_name(kind, &crate::tree_png::today());
    match crate::tree_png::save(heading, lines, &name) {
        Ok(()) => (true, format!("画像を保存しました（{name}）")),
        Err(e) => (false, e),
    }
}

fn tree_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let s = this.borrow();
    let l = &s.library;
    ui.label(
        RichText::new(
            "末端の論文の「🔍 自動サーチ」で関連論文を探し、自動サーチ論文として下に出します。「◎ 選ぶ」で、その論文の枝のほかを薄くできます。",
        )
        .size(12.5)
        .color(p.weak),
    );
    ui.add_space(6.0);
    trail_section(&s, ui, p, actions);
    if l.nodes.is_empty() {
        if l.loaded {
            ui.label(
                RichText::new(
                    "まだ論文がありません。「見た論文」や「AI 検索」の結果の「論文ツリーに追加」から入れてください。",
                )
                .color(p.weak),
            );
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("🔗 論文ツリーをコピー（Markdown）")
            .on_hover_text(
                "論文ツリーを、題名に arXiv のリンクを付けた入れ子のリストにしてコピーします。メモやチャットに貼って共有できます",
            )
            .clicked()
        {
            actions.push(Action::CopyTree);
        }
        if ui
            .button("🖼 PNG で保存")
            .on_hover_text(
                "論文ツリーを画像（PNG）にして保存します。論文を選んでいれば、ほかの論文を薄くした図になります",
            )
            .clicked()
        {
            actions.push(Action::SaveTreePng);
        }
        if let Some((ok, m)) = &s.share_message {
            ui.label(
                RichText::new(m)
                    .size(12.5)
                    .color(if *ok { p.ok } else { p.error }),
            );
        }
    });
    // 選んだ論文（ツリーから外した後なら選んでいないのと同じ）と、薄くしない枝（#78）
    let focus = l
        .focus
        .as_deref()
        .filter(|f| l.nodes.iter().any(|n| n.paper_id == *f));
    let branch = focus.map(|f| paper_reader_shared::tree_image::branch_of(&l.nodes, f));
    if let Some(f) = focus {
        let title = l
            .nodes
            .iter()
            .find(|n| n.paper_id == f)
            .map_or("", |n| n.title.as_str());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "◎ 「{}」とその親・子の論文のほかを薄くしています",
                    paper_reader_shared::tree_image::clip_title(title, 40)
                ))
                .size(12.5)
                .color(p.accent),
            );
            if theme::subtle_button(ui, "✕ やめる").clicked() {
                actions.push(Action::Focus(None));
            }
        });
    }
    ui.add_space(4.0);
    let later: HashSet<&str> = s.read_later.items.iter().map(|i| i.id.as_str()).collect();
    let order = tree_order(&l.nodes);
    // 畳んだ論文の下は出さない
    let mut hidden_below: Option<usize> = None;
    for (i, depth) in order {
        if let Some(d) = hidden_below {
            if depth > d {
                continue;
            }
            hidden_below = None;
        }
        let node = &l.nodes[i];
        let leaf = is_leaf(&l.nodes, &node.paper_id);
        let collapsed = l.collapsed.contains(&node.paper_id);
        if collapsed {
            hidden_below = Some(depth);
        }
        let suggestions: Vec<&AutoSuggestion> = l
            .suggestions
            .iter()
            .filter(|sg| sg.parent_id == node.paper_id)
            .collect();
        let dimmed = branch.as_ref().is_some_and(|b| !b.contains(&node.paper_id));
        ui.horizontal(|ui| {
            if dimmed {
                ui.set_opacity(DIMMED_OPACITY);
            }
            ui.add_space(INDENT * depth as f32);
            ui.vertical(|ui| {
                tree_row(
                    ui,
                    p,
                    l,
                    node,
                    RowState {
                        leaf,
                        collapsed,
                        has_suggestions: !suggestions.is_empty(),
                        visited: s.trail.visited(&node.paper_id),
                        focused: focus == Some(node.paper_id.as_str()),
                    },
                    actions,
                );
                if !collapsed {
                    suggestions_view(ui, p, l, node, &suggestions, &later, actions);
                }
            });
        });
        ui.add_space(6.0);
    }
}

/// ツリー画面の上の「読み進めた道すじ」（#72。保存しない）。押すとその論文へ、arXiv の論文は「＋ ツリーへ」で保存できる。
fn trail_section(s: &state::Shared, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let trail = &s.trail;
    if trail.is_empty() {
        return;
    }
    let saved: HashSet<&str> = s
        .library
        .nodes
        .iter()
        .map(|n| n.paper_id.as_str())
        .collect();
    theme::card(ui, |ui| {
        ui.label(
            RichText::new(format!(
                "🌿 読み進めた道すじ（{} 本。保存しない）",
                trail.nodes().len()
            ))
            .strong()
            .color(p.strong),
        );
        crate::trail_view::legend(ui, p);
        if ui
            .small_button("🖼 PNG で保存")
            .on_hover_text("読み進めた道すじを画像（PNG）にして保存します")
            .clicked()
        {
            actions.push(Action::SaveTrailPng);
        }
        ui.add_space(4.0);
        let mut adds = Vec::new();
        let clicked = crate::trail_view::tree(ui, p, trail, |ui, i| {
            let node = &trail.nodes()[i];
            let Some(id) = paper_reader_shared::library::arxiv_base_id(&node.id) else {
                return;
            };
            if saved.contains(id) {
                ui.label(RichText::new("🌳 論文ツリーにあり").size(11.5).color(p.ok));
                return;
            }
            if ui
                .small_button("＋ 論文ツリーへ")
                .on_hover_text(
                    "保存している論文ツリーに足します（元の論文が論文ツリーにあれば、その下に）",
                )
                .clicked()
            {
                let parent = node
                    .parent
                    .and_then(|pi| {
                        paper_reader_shared::library::arxiv_base_id(&trail.nodes()[pi].id)
                    })
                    .filter(|pid| saved.contains(pid))
                    .map(str::to_string);
                adds.push(LibraryPut {
                    paper_id: id.to_string(),
                    parent_id: parent,
                    title: node.title.clone(),
                    authors: Vec::new(),
                    summary: String::new(),
                });
            }
        });
        if let Some(i) = clicked {
            actions.push(Action::TrailJump(i));
        }
        actions.extend(adds.into_iter().map(Action::AddToTree));
    });
    ui.add_space(8.0);
}

/// 論文ツリーの 1 行の状態。
struct RowState {
    leaf: bool,
    collapsed: bool,
    has_suggestions: bool,
    /// 読み進めた道すじにあるか（引用から読み進めたか）
    visited: Option<bool>,
    /// 選んでいる論文か（#78）
    focused: bool,
}

fn tree_row(
    ui: &mut egui::Ui,
    p: &Palette,
    l: &LibraryState,
    node: &LibraryNode,
    row: RowState,
    actions: &mut Vec<Action>,
) {
    let RowState {
        leaf,
        collapsed,
        has_suggestions,
        visited,
        focused,
    } = row;
    let stroke = if focused {
        egui::Stroke::new(2.0, p.accent)
    } else {
        egui::Stroke::new(1.0, p.card_stroke)
    };
    theme::card_with_stroke(ui, stroke, |ui| {
        ui.horizontal(|ui| {
            if !leaf || has_suggestions {
                let arrow = if collapsed { "▸" } else { "▾" };
                if ui
                    .add(egui::Button::new(arrow).frame(false))
                    .on_hover_text(if collapsed { "開く" } else { "畳む" })
                    .clicked()
                {
                    actions.push(Action::ToggleCollapse(node.paper_id.clone()));
                }
            }
            let title = ui
                .add(
                    egui::Label::new(
                        RichText::new(&node.title)
                            .size(14.5)
                            .strong()
                            .color(p.strong),
                    )
                    .sense(egui::Sense::click())
                    .wrap(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("この論文を開きます");
            if title.clicked() {
                actions.push(Action::Open(node.paper_id.clone()));
            }
            // この作業で読み進めた論文には印（引用から読み進めたなら 📎 も）
            if let Some(via_citation) = visited {
                let (mark, tip) = if via_citation {
                    ("👣📎", "この作業で、引用から読み進めた論文")
                } else {
                    ("👣", "この作業で読み進めた論文")
                };
                ui.label(RichText::new(mark).size(13.0)).on_hover_text(tip);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "arXiv:{}　{}",
                    node.paper_id,
                    crate::app::authors_line(&node.authors)
                ))
                .size(12.0)
                .color(p.weak),
            );
        });
        ui.horizontal_wrapped(|ui| {
            if theme::subtle_button(ui, "読む").clicked() {
                actions.push(Action::Open(node.paper_id.clone()));
            }
            let (label, tip, next) = if focused {
                ("✕ 選ぶのをやめる", "ほかの論文を薄くするのをやめます", None)
            } else {
                (
                    "◎ 選ぶ",
                    "この論文と、その親・子の論文のほかを薄くします（PNG で保存したときも同じ）",
                    Some(node.paper_id.clone()),
                )
            };
            if theme::subtle_button(ui, label).on_hover_text(tip).clicked() {
                actions.push(Action::Focus(next));
            }
            if theme::subtle_button(ui, "🕸 引用グラフ")
                .on_hover_text("この論文を中心に、引用している論文をグラフで表示します")
                .clicked()
            {
                actions.push(Action::ShowGraph(node.paper_id.clone(), node.title.clone()));
            }
            if leaf {
                if l.auto_running.contains(&node.paper_id) {
                    ui.spinner();
                    ui.label(RichText::new("自動サーチ中…（LLM と arXiv の順番待ちを含む）").size(12.5).color(p.weak));
                } else if theme::subtle_button(ui, if has_suggestions { "🔍 自動サーチし直す" } else { "🔍 自動サーチ" })
                    .on_hover_text("この論文の題名と概要から LLM が検索キーワードを作り、関連論文を arXiv で探します")
                    .clicked()
                {
                    actions.push(Action::AutoSearch(node.paper_id.clone()));
                }
            }
            let exclude = descendants(&l.nodes, &node.paper_id);
            if let Some(parent) = add_menu(ui, "親を変える ▾", &l.nodes, &exclude)
                && parent != node.parent_id
            {
                actions.push(Action::AddToTree(LibraryPut {
                    paper_id: node.paper_id.clone(),
                    parent_id: parent,
                    title: node.title.clone(),
                    authors: node.authors.clone(),
                    summary: String::new(),
                }));
            }
            if theme::subtle_button(ui, "外す")
                .on_hover_text("論文ツリーから外します（下の論文はひとつ上に付け替えます）")
                .clicked()
            {
                actions.push(Action::Remove(node.paper_id.clone()));
            }
        });
        if let Some(e) = l.auto_errors.get(&node.paper_id) {
            ui.label(RichText::new(e).size(12.5).color(p.error));
        }
    });
}

fn suggestions_view(
    ui: &mut egui::Ui,
    p: &Palette,
    l: &LibraryState,
    node: &LibraryNode,
    suggestions: &[&AutoSuggestion],
    later: &HashSet<&str>,
    actions: &mut Vec<Action>,
) {
    if suggestions.is_empty() {
        return;
    }
    ui.add_space(4.0);
    egui::CollapsingHeader::new(
        RichText::new(format!("自動サーチ論文（{}）", suggestions.len()))
            .size(13.0)
            .color(p.accent),
    )
    .id_salt(("auto_suggestions", &node.paper_id))
    .default_open(true)
    .show(ui, |ui| {
        let running = l.investigating.contains(&node.paper_id);
        ui.horizontal_wrapped(|ui| {
            if suggestions.iter().any(|sg| sg.investigation.is_none())
                && investigate_button(ui, running)
            {
                actions.push(Action::InvestigateTop(node.paper_id.clone()));
            }
        });
        // 調べたものは関連度の高い順に、まだのものは見つけた順に
        let mut sorted: Vec<&&AutoSuggestion> = suggestions.iter().collect();
        sorted.sort_by_key(|sg| {
            std::cmp::Reverse(sg.investigation.as_ref().map_or(0, |r| r.relevance))
        });
        for sg in sorted {
            let local = l.investigations.get(&inv_key(&node.paper_id, &sg.item.id));
            let done = sg.investigation.clone().map(InvState::Done);
            let inv = match (&done, local) {
                (Some(d), _) => Some(d),
                (None, Some(InvState::Done(_))) | (None, None) => None,
                (None, Some(other)) => Some(other),
            };
            paper_card(
                ui,
                p,
                &sg.item,
                Some(&sg.query),
                inv,
                CardCtx {
                    scope: &node.paper_id,
                    in_tree: false,
                    later: later.contains(sg.item.id.as_str()),
                    nodes: &l.nodes,
                    default_parent: Some(node),
                },
                actions,
            );
            ui.add_space(6.0);
        }
    });
}

fn visited_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    let stale = {
        let s = this.borrow();
        s.papers_stale || matches!(s.papers, PapersStatus::NotLoaded)
    };
    if stale {
        state::refresh_papers(this, &ctx);
    }
    let s = this.borrow();
    ui.label(
        RichText::new("開いたことのある論文です。「論文ツリーに追加」で、ほかの論文の下などに入れて整理できます。")
            .size(12.5)
            .color(p.weak),
    );
    ui.add_space(6.0);
    let papers = match &s.papers {
        PapersStatus::Loaded(r) => &r.papers,
        PapersStatus::Error(e) => {
            crate::app::notice(ui, p, e);
            return;
        }
        _ => {
            ui.spinner();
            return;
        }
    };
    let l = &s.library;
    let tree_ids: HashSet<&str> = l.nodes.iter().map(|n| n.paper_id.as_str()).collect();
    let mut shown = 0;
    for paper in papers {
        // PDF はツリーに入れられないので「📄 PDF」で扱う
        let Some(base) = openable_base_id(&paper.id) else {
            continue;
        };
        shown += 1;
        theme::card(ui, |ui| {
            let title = ui
                .add(
                    egui::Label::new(
                        RichText::new(&paper.title)
                            .size(14.5)
                            .strong()
                            .color(p.strong),
                    )
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if title.clicked() {
                actions.push(Action::Open(base.to_string()));
            }
            ui.label(
                RichText::new(format!(
                    "{}:{base}・{}",
                    paper_reader_shared::paper_source_name(base),
                    crate::app::format_time(paper.last_opened_at)
                ))
                .size(12.5)
                .color(p.text),
            );
            ui.horizontal_wrapped(|ui| {
                if theme::primary_button(ui, "読む", true).clicked() {
                    actions.push(Action::Open(base.to_string()));
                }
                if ui
                    .button("👥 全員に公開")
                    .on_hover_text("このサーバーの利用者の「共有された論文」に並べます")
                    .clicked()
                {
                    actions.push(Action::Publish(SharePut {
                        kind: PublishKind::Paper,
                        ref_id: base.to_string(),
                        title: paper.title.clone(),
                        authors: Vec::new(),
                        note: String::new(),
                        listed: true,
                    }));
                }
                if tree_ids.contains(base) {
                    theme::chip(ui, "論文ツリーにあり", p.ok, p.ok.gamma_multiply(0.15));
                } else if let Some(parent) =
                    add_menu(ui, "＋ 論文ツリーに追加 ▾", &l.nodes, &HashSet::new())
                {
                    actions.push(Action::AddToTree(LibraryPut {
                        paper_id: base.to_string(),
                        parent_id: parent,
                        title: paper.title.clone(),
                        authors: Vec::new(),
                        summary: String::new(),
                    }));
                }
            });
        });
        ui.add_space(6.0);
    }
    if shown == 0 {
        ui.label(
            RichText::new("まだ論文を開いていません（PDF は「📄 PDF」にあります）。").color(p.text),
        );
    }
}

/// この画面で開ける論文（PDF 以外）の版なしの ID。
fn openable_base_id(id: &str) -> Option<&str> {
    let id = id.trim();
    let base = match id.rsplit_once('v') {
        Some((b, v)) if !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()) => b,
        _ => id,
    };
    paper_reader_shared::is_openable_paper_id(base).then_some(base)
}
