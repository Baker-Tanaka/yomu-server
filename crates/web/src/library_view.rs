//! 論文ライブラリ: 論文を読む 2 ペインとは別の、全画面の検索・管理ページ。
//!
//! - AI 検索: 1 つの文章から LLM が検索キーワードを作り（`/api/library/queries`）、arXiv で順に探して結果をまとめる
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
    LibraryNode, LibraryPut, QueriesRequest, arxiv_base_id, descendants, is_leaf, tree_order,
};
use paper_reader_shared::{ReadLaterPut, SearchItem, SearchSort};

use crate::dom;
use crate::state::{self, PapersStatus, SharedRef};
use crate::theme::{self, Palette};

/// 検索欄の案内
pub const PROMPT_HINT: &str = "探したい研究を文章で（例: 拡散モデルで分子を生成する研究）";
/// 内容の幅の上限（広い画面で行が長くなりすぎないように）
const MAX_CONTENT_WIDTH: f32 = 880.0;
/// ツリーの 1 段の字下げ
const INDENT: f32 = 18.0;

/// ページの中の切り替え。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LibraryView {
    #[default]
    Search,
    Tree,
    Graph,
    Visited,
}

impl LibraryView {
    fn title(self) -> &'static str {
        match self {
            LibraryView::Search => "AI 検索",
            LibraryView::Tree => "論文のツリー",
            LibraryView::Graph => "引用グラフ",
            LibraryView::Visited => "見た論文",
        }
    }

    fn description(self) -> &'static str {
        match self {
            LibraryView::Search => {
                "探したい研究を文章で書くと、AI が arXiv の検索キーワードを作って探します"
            }
            LibraryView::Tree => {
                "論文どうしを親子でつないで整理します。自動サーチで関連論文を探し、自動調査で概要を読みます"
            }
            LibraryView::Graph => "論文が引用している論文を点と線で見て、たどって広げます",
            LibraryView::Visited => "これまでに開いた論文（最後に開いた順）",
        }
    }
}

/// PC のサイドバーの幅
const NAV_WIDTH: f32 = 196.0;

/// PC の左のサイドバー（Teedy のように、論文の置き場所を種類ごとに並べる）。
fn sidebar(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, view: LibraryView, tree_count: usize) {
    let ctx = ui.ctx().clone();
    let (visited, later) = {
        let s = this.borrow();
        let visited = match &s.papers {
            PapersStatus::Loaded(r) => Some(r.papers.len()),
            _ => None,
        };
        (visited, s.read_later.items.len())
    };
    ui.spacing_mut().item_spacing.y = 2.0;
    if theme::subtle_button(ui, "← 論文に戻る")
        .on_hover_text("読む画面に戻ります（Esc）")
        .clicked()
    {
        close(this, &ctx);
    }
    ui.add_space(10.0);
    ui.label(
        RichText::new("📚 論文ライブラリ")
            .size(16.0)
            .strong()
            .color(p.strong),
    );
    let mut chosen = None;
    let mut item =
        |ui: &mut egui::Ui, v: LibraryView, icon: &str, label: &str, n: Option<usize>| {
            if theme::nav_item(ui, icon, label, n, view == v).clicked() {
                chosen = Some(v);
            }
        };
    theme::nav_heading(ui, "探す");
    item(ui, LibraryView::Search, "🔎", "AI 検索", None);
    theme::nav_heading(ui, "整理する");
    item(ui, LibraryView::Tree, "🌳", "ツリー", Some(tree_count));
    item(ui, LibraryView::Graph, "🕸", "引用グラフ", None);
    theme::nav_heading(ui, "履歴");
    item(ui, LibraryView::Visited, "🕘", "見た論文", visited);
    if let Some(v) = chosen {
        this.borrow_mut().library.view = v;
    }
    // 後で読む・PDF は読む画面の「検索」にあるので、そこへ移る
    theme::nav_heading(ui, "読む画面");
    let mut goto = None;
    if theme::nav_item(ui, "📥", "後で読む", Some(later), false)
        .on_hover_text("読む画面の「検索」タブの「後で読む」を開きます")
        .clicked()
    {
        goto = Some(state::SearchView::Later);
    }
    if theme::nav_item(ui, "📄", "PDF", None, false)
        .on_hover_text("読む画面の「検索」タブの「PDF」（アップロードした PDF）を開きます")
        .clicked()
    {
        goto = Some(state::SearchView::Pdf);
    }
    if let Some(v) = goto {
        close(this, &ctx);
        state::show_tab(this, state::Tab::Search);
        this.borrow_mut().search_view = v;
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
    /// 開いたときに検索欄にフォーカスを移す
    pub focus_input: bool,
    /// 引用グラフ
    pub graph: crate::citation_graph::GraphState,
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

/// 論文を開いて、読む画面に戻る。
fn open_paper(this: &SharedRef, ctx: &egui::Context, id: &str) {
    close(this, ctx);
    state::open_paper(this, ctx, format!("https://arxiv.org/abs/{id}"));
}

/// AI 検索: LLM に検索キーワードを作らせ、arXiv で 1 つずつ探して結果を足していく。
pub fn search(this: &SharedRef, ctx: &egui::Context, prompt: &str) {
    let prompt = paper_reader_shared::normalize_whitespace(prompt);
    if prompt.is_empty() {
        return;
    }
    let seq = {
        let mut s = this.borrow_mut();
        let l = &mut s.library;
        l.search_seq += 1;
        l.prompt = prompt.clone();
        l.making_queries = true;
        l.queries.clear();
        l.hits.clear();
        l.search_error = None;
        l.investigations
            .retain(|k, _| !k.starts_with(&inv_key(SEARCH_SCOPE, "")));
        l.investigating.remove(SEARCH_SCOPE);
        l.search_seq
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::library_queries(&QueriesRequest { prompt }).await;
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
            let result = crate::api::fetch_search(query, 0, SearchSort::Relevance).await;
            if !current(&this) {
                return;
            }
            let state = match result {
                Ok(r) => {
                    let mut s = this.borrow_mut();
                    let hits = &mut s.library.hits;
                    let before = hits.len();
                    for item in r.items {
                        if !hits.iter().any(|h| h.item.id == item.id) {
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
}

/// 全画面のページ。`overlay` は検索欄（HTML の入力欄）を `rect` に重ね、重ねたら true を返す。
pub fn page(
    this: &SharedRef,
    ui: &mut egui::Ui,
    overlay: &mut dyn FnMut(&mut egui::Ui, egui::Rect, &str, &str) -> bool,
) {
    let p = theme::palette(ui.ctx());
    let ctx = ui.ctx().clone();
    let mobile = dom::is_mobile();

    let (view, tree_count, loading) = {
        let s = this.borrow();
        (s.library.view, s.library.nodes.len(), s.library.loading)
    };
    if mobile {
        // スマホは幅が足りないので、見出しと横並びの切り替えにする
        ui.horizontal(|ui| {
            if theme::subtle_button(ui, "← 論文に戻る").clicked() {
                close(this, &ctx);
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new("📚 論文ライブラリ")
                    .size(16.0)
                    .strong()
                    .color(p.strong),
            );
        });
        ui.add_space(8.0);
        let mut view = view;
        let tree_label = if tree_count > 0 {
            format!("ツリー {tree_count}")
        } else {
            "ツリー".to_string()
        };
        if theme::segmented(
            ui,
            &mut view,
            &[
                (LibraryView::Search, "AI 検索"),
                (LibraryView::Tree, tree_label.as_str()),
                (LibraryView::Graph, "引用グラフ"),
                (LibraryView::Visited, "見た論文"),
            ],
        ) {
            this.borrow_mut().library.view = view;
        }
        ui.add_space(8.0);
    } else {
        // PC は Teedy のように、左のサイドバーで見るものを選び、右に一覧・詳しい情報を出す
        egui::Panel::left("library-nav")
            .resizable(false)
            .exact_size(NAV_WIDTH)
            .show_separator_line(true)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 14,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| sidebar(this, ui, &p, view, tree_count));
        ui.add_space(4.0);
        ui.label(
            RichText::new(view.title())
                .size(19.0)
                .strong()
                .color(p.strong),
        );
        ui.label(RichText::new(view.description()).size(12.5).color(p.weak));
        ui.add_space(10.0);
    }
    let view = this.borrow().library.view;
    let (error, notice) = {
        let s = this.borrow();
        (s.library.error.clone(), s.library.notice.clone())
    };
    for msg in [error, notice].into_iter().flatten() {
        crate::app::notice(ui, &p, &msg);
        ui.add_space(6.0);
    }
    if loading && tree_count == 0 && matches!(view, LibraryView::Tree | LibraryView::Visited) {
        ui.spinner();
    }

    // 検索欄はスクロールの外に置く（入力中に動かないように）
    if view == LibraryView::Search {
        prompt_bar(this, ui, &p, overlay);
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
                    LibraryView::Search => search_view(this, ui, &p, &mut actions),
                    LibraryView::Tree => tree_view(this, ui, &p, &mut actions),
                    LibraryView::Visited => visited_view(this, ui, &p, &mut actions),
                    LibraryView::Graph => {}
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
        }
    }
}

fn prompt_bar(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    overlay: &mut dyn FnMut(&mut egui::Ui, egui::Rect, &str, &str) -> bool,
) {
    use crate::search_input::Field;
    let text = crate::search_input::value(Field::Library);
    let busy = this.borrow().library.making_queries;
    let mut submit = crate::search_input::take_submitted(Field::Library) && !text.trim().is_empty();
    ui.horizontal(|ui| {
        let button_width = 64.0;
        let width = ui.available_width().min(MAX_CONTENT_WIDTH) - button_width - 8.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 34.0), egui::Sense::hover());
        let placed = overlay(ui, rect, &text, PROMPT_HINT);
        if placed && std::mem::take(&mut this.borrow_mut().library.focus_input) {
            crate::search_input::focus(Field::Library);
        }
        ui.scope(|ui| {
            ui.set_min_size(egui::vec2(button_width, 34.0));
            if theme::primary_button(ui, "探す", !text.trim().is_empty() && !busy)
                .on_hover_text("LLM が文章から検索キーワードを作り、arXiv で探します")
                .clicked()
            {
                submit = true;
            }
        });
    });
    ui.label(
        RichText::new(
            "LLM が文章から英語の検索キーワードを作り、arXiv で順に探します（日本語でも書けます）",
        )
        .size(12.0)
        .color(p.weak),
    );
    if submit && !busy {
        search(this, ui.ctx(), &text);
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
                "見つけた論文は「読む」で開き、「ツリーに追加」で論文どうしの親子に整理できます。\
                 「関連度の高い論文を調査」を押すと、LLM が上位の論文の概要を読んで要点をまとめます。",
            )
            .color(p.weak),
        );
        return;
    }
    if l.making_queries {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("LLM が検索キーワードを考えています…").color(p.weak));
        });
    }
    if !l.queries.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("検索キーワード:").size(12.5).color(p.weak));
            for (q, st) in &l.queries {
                let label = match st {
                    QueryState::Waiting => format!("{q} …"),
                    QueryState::Running => format!("{q} 🔎"),
                    QueryState::Done(n) => format!("{q} ✓ {n}"),
                    QueryState::Failed(_) => format!("{q} ✕"),
                };
                let chip = theme::chip(ui, &label, p.accent, p.accent_soft);
                if let QueryState::Failed(e) = st {
                    chip.on_hover_text(e);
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
                RichText::new("見つかりませんでした。言い方を変えてみてください。").color(p.weak),
            );
        }
        return;
    }

    let running = l.investigating.contains(SEARCH_SCOPE);
    let mut sort = l.sort_by_relevance;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("{} 件", l.hits.len()))
                .size(12.5)
                .color(p.weak),
        );
        if investigate_button(ui, running) {
            actions.push(Action::InvestigateTop(SEARCH_SCOPE.to_string()));
        }
        ui.checkbox(&mut sort, "調査した関連度の高い順");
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
        ui.add_space(8.0);
    }
    drop(s);
    if sort != this.borrow().library.sort_by_relevance {
        this.borrow_mut().library.sort_by_relevance = sort;
    }
}

fn investigate_button(ui: &mut egui::Ui, running: bool) -> bool {
    if running {
        ui.spinner();
        ui.label(RichText::new("調査中…").size(12.5));
        return false;
    }
    theme::subtle_button(
        ui,
        &format!("🔬 関連度の高い論文を調査（上位 {INVESTIGATE_BATCH} 件）"),
    )
    .on_hover_text("LLM が論文の概要（abstract）を読み、関連度・要点・関連の理由をまとめます。押すたびに次の論文を調べます")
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
    theme::card(ui, |ui| {
        let title = ui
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
        if title.clicked() {
            actions.push(Action::Open(item.id.clone()));
        }
        ui.label(
            RichText::new(crate::app::authors_line(&item.authors))
                .size(12.5)
                .color(p.text),
        );
        ui.horizontal_wrapped(|ui| {
            if !item.primary_category.is_empty() {
                theme::chip(ui, &item.primary_category, p.accent, p.accent_soft);
            }
            ui.label(RichText::new(&item.published).size(12.0).color(p.weak));
            ui.label(
                RichText::new(format!("arXiv:{}", item.id))
                    .size(12.0)
                    .color(p.weak),
            );
            if let Some(q) = query {
                ui.label(
                    RichText::new(format!("「{q}」で発見"))
                        .size(12.0)
                        .color(p.weak),
                );
            }
        });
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
                        RichText::new("調査の順番待ち・調査中…")
                            .size(12.5)
                            .color(p.weak),
                    );
                });
            }
            Some(InvState::Failed(e)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("調査できませんでした: {e}"))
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
        egui::CollapsingHeader::new(RichText::new("概要").size(12.5).color(p.weak))
            .id_salt(("lib_abstract", c.scope, &item.id))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(RichText::new(&item.summary).size(13.5).color(p.text));
            });
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "読む", true).clicked() {
                actions.push(Action::Open(item.id.clone()));
            }
            if inv.is_none()
                && theme::subtle_button(ui, "🔬 調査")
                    .on_hover_text("LLM が概要を読んで要点をまとめます")
                    .clicked()
            {
                actions.push(Action::Investigate(job()));
            }
            if c.in_tree {
                theme::chip(ui, "ツリーにあり", p.ok, p.ok.gamma_multiply(0.15));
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
                if let Some(parent) = add_menu(ui, "＋ ツリーに追加 ▾", c.nodes, &HashSet::new())
                {
                    actions.push(Action::AddToTree(put_from_item(item, parent.as_deref())));
                }
            }
            if !c.later && theme::subtle_button(ui, "＋ 後で読む").clicked() {
                actions.push(Action::AddLater(ReadLaterPut {
                    paper_id: item.id.clone(),
                    title: item.title.clone(),
                    authors: item.authors.clone(),
                }));
            }
            ui.hyperlink_to(
                RichText::new("arXiv ↗").size(12.5),
                format!("https://arxiv.org/abs/{}", item.id),
            );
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

fn tree_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let s = this.borrow();
    let l = &s.library;
    ui.label(
        RichText::new(
            "論文どうしの親子で整理します。末端の論文の「🔍 自動サーチ」で関連論文を探し、自動サーチ論文として下に出します。",
        )
        .size(12.5)
        .color(p.weak),
    );
    ui.add_space(6.0);
    if l.nodes.is_empty() {
        if l.loaded {
            ui.label(
                RichText::new(
                    "まだ論文がありません。「見た論文」や「AI 検索」の結果の「ツリーに追加」から入れてください。",
                )
                .color(p.weak),
            );
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("🔗 ツリーをコピー（Markdown）")
            .on_hover_text(
                "ツリーを、題名に arXiv のリンクを付けた入れ子のリストにしてコピーします。メモやチャットに貼って共有できます",
            )
            .clicked()
        {
            actions.push(Action::CopyTree);
        }
        if let Some((ok, m)) = &s.share_message {
            ui.label(
                RichText::new(m)
                    .size(12.5)
                    .color(if *ok { p.ok } else { p.error }),
            );
        }
    });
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
        ui.horizontal(|ui| {
            ui.add_space(INDENT * depth as f32);
            ui.vertical(|ui| {
                tree_row(
                    ui,
                    p,
                    l,
                    node,
                    leaf,
                    collapsed,
                    !suggestions.is_empty(),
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

#[allow(clippy::too_many_arguments)]
fn tree_row(
    ui: &mut egui::Ui,
    p: &Palette,
    l: &LibraryState,
    node: &LibraryNode,
    leaf: bool,
    collapsed: bool,
    has_suggestions: bool,
    actions: &mut Vec<Action>,
) {
    theme::card(ui, |ui| {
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
                .on_hover_text("ツリーから外します（下の論文はひとつ上に付け替えます）")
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
        RichText::new("開いたことのある論文です。「ツリーに追加」で、ほかの論文の下などに入れて整理できます。")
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
        // PDF などの arXiv 以外はツリーに入れられないので出さない
        let Some(base) = arxiv_base_id(&paper.id) else {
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
                    "arXiv:{base}　{}",
                    crate::app::format_time(paper.last_opened_at)
                ))
                .size(12.0)
                .color(p.weak),
            );
            ui.horizontal_wrapped(|ui| {
                if theme::subtle_button(ui, "読む").clicked() {
                    actions.push(Action::Open(base.to_string()));
                }
                if tree_ids.contains(base) {
                    theme::chip(ui, "ツリーにあり", p.ok, p.ok.gamma_multiply(0.15));
                } else if let Some(parent) =
                    add_menu(ui, "＋ ツリーに追加 ▾", &l.nodes, &HashSet::new())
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
        ui.label(RichText::new("まだ arXiv の論文を開いていません。").color(p.weak));
    }
}
