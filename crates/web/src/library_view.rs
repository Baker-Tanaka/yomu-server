//! 論文ライブラリ: 論文を読む 2 ペインとは別の、全画面の検索・管理ページ。
//!
//! 作業の流れ（探す → 読む → 集める → 整理する → 共有する）に合わせて、ホームと新着・テーマ（Sheaf）・論文・共有にまとめる。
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
use crate::theme::{self, MarkButton as _, Palette};

/// 検索欄の案内
pub const PROMPT_HINT: &str = "探したい研究を文章で（例: 拡散モデルで分子を生成する研究）。論文の URL・arXiv ID も入れられます";
/// スマホの検索欄の案内（幅が狭いので短く）
pub const PROMPT_HINT_SHORT: &str = "探したい研究を文章で（URL も可）";
/// 内容の幅の上限（広い画面で行が長くなりすぎないように）
const MAX_CONTENT_WIDTH: f32 = 880.0;
/// 比較表は列が多いので広く使う
const TABLE_WIDTH: f32 = 1400.0;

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
    /// 論文グラフ（#81。論文ツリーと引用グラフをまとめた）。サイドバーには出さず、Sheaf から開く
    Graph,
    /// 論文と論文グラフ・系統図のまとまり（#119）
    Sheaves,
    /// タグで探す（#73）
    Tags,
    /// LLM 連携（#125。右上の「LLM 連携」から開く）
    Connect,
    /// 共有グループ（#106）
    Groups,
    /// 自分のライブラリ全体への質問
    Ask,
    /// 新着のお知らせ
    Watch,
    /// 用語集
    Glossary,
    /// AI エージェントの調査の記録
    Research,
}

impl LibraryView {
    /// スマホの切り替えに並べるもの（PC のサイドバーは [`Self::nav`] でまとめる）。論文グラフ・前の版の調査の記録・全部の文書への質問は Sheaf の中から、
    /// LLM 連携は右上から開く
    const ALL: [LibraryView; 11] = [
        LibraryView::Home,
        LibraryView::Watch,
        LibraryView::Sheaves,
        LibraryView::Search,
        LibraryView::Mine,
        LibraryView::Later,
        LibraryView::Visited,
        LibraryView::Pdf,
        LibraryView::Shared,
        LibraryView::Groups,
        LibraryView::Glossary,
    ];

    /// 同じ項目の中で切り替えて見るもの（PC は見出しの下の切り替え、スマホは上の切り替えに並ぶ）
    fn siblings(self) -> &'static [LibraryView] {
        match self.nav() {
            LibraryView::Mine => &[
                LibraryView::Mine,
                LibraryView::Later,
                LibraryView::Visited,
                LibraryView::Pdf,
            ],
            LibraryView::Shared => &[LibraryView::Shared, LibraryView::Groups],
            _ => &[],
        }
    }

    /// サイドバーでの名前（中に切り替えがあるものは、まとめた名前）
    fn nav_label(self) -> &'static str {
        match self {
            LibraryView::Mine => "手元の論文",
            LibraryView::Shared => "共有",
            v => v.label(),
        }
    }

    /// 初めて来たときに説明を出すか（名前を見れば分かる画面には出さない）
    fn needs_tip(self) -> bool {
        matches!(
            self,
            LibraryView::Sheaves | LibraryView::Graph | LibraryView::Glossary | LibraryView::Search
        )
    }

    fn icon(self) -> &'static str {
        match self {
            LibraryView::Home => "\u{E2C2}",
            LibraryView::Search => "\u{E30C}",
            LibraryView::Later => "\u{E010}",
            LibraryView::Visited => "\u{E1A0}",
            LibraryView::Pdf => "\u{E23A}",
            LibraryView::Shared => "\u{E4D6}",
            LibraryView::Graph => "\u{EB58}",
            LibraryView::Mine => "\u{E46A}",
            LibraryView::Tags => "\u{E478}",
            LibraryView::Connect => "\u{E6A2}",
            LibraryView::Groups => "\u{E68E}",
            LibraryView::Sheaves => "\u{E466}",
            LibraryView::Ask => "\u{E3E8}",
            LibraryView::Watch => "\u{E0CE}",
            LibraryView::Glossary => "\u{E8F2}",
            LibraryView::Research => "\u{E198}",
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
            LibraryView::Graph => "論文グラフ",
            LibraryView::Mine => "マイライブラリ",
            LibraryView::Tags => "タグで探す",
            LibraryView::Connect => "LLM 連携",
            LibraryView::Groups => "共有グループ",
            LibraryView::Sheaves => "Sheaf",
            LibraryView::Ask => "すべての文書に聞く",
            LibraryView::Watch => "新着",
            LibraryView::Glossary => "用語集",
            LibraryView::Research => "過去の調査の記録",
        }
    }

    /// 見出しの下の 1 行の説明（何のための場所か）
    fn description(self) -> &'static str {
        match self {
            LibraryView::Home => "探す・続きを読む・共有された論文を見る、の入口です",
            LibraryView::Search => {
                "探したい研究を日本語の文章で書くと、AI が英語の検索キーワードを作って探します。arXiv の URL・ID ならその論文を出します。\
                 「AI が上位を読む」を押すと、上位の論文の概要を読んで関連度と要点をまとめます"
            }
            LibraryView::Later => "あとで読むために積んだ論文（後から積んだものが上）",
            LibraryView::Visited => "これまでに開いた論文（最後に開いた順）",
            LibraryView::Pdf => {
                "アップロードした PDF と、サイトから取ってきた論文の PDF。公開したもの以外は自分だけが見られます"
            }
            LibraryView::Shared => {
                "このサーバーの利用者が公開した論文（全員か、あなたの入っている共有グループに）。公開した人と日付つき"
            }
            LibraryView::Graph => {
                "保存した論文の親子・引用・自動サーチ論文を 1 つのグラフで見て、たどって広げ、整理します\
                 （\u{E39C} 読み進めた道すじは保存しない別のものです）"
            }
            LibraryView::Mine => {
                "共有せずに自分だけの一覧に登録した論文。タグ（説明つき）を付けて整理し、タグで絞れます"
            }
            LibraryView::Sheaves => {
                "1 つのテーマの調査をまとめる場所（Sheaf）。知りたいこと・結論・比較表・論文・グラフを持ち、AI に下書きを頼めます。論文グラフもここから開きます"
            }
            LibraryView::Ask => {
                "持っている論文・PDF の全体に質問すると、根拠の文書と場所を付けて答えます"
            }
            LibraryView::Watch => {
                "追いかけたいテーマの新しい論文が、毎週月曜の朝に届きます（arXiv から探します）。Sheaf・共有グループ・全員にも届けられます"
            }
            LibraryView::Research => {
                "AI エージェントに頼んだ調査ごとに、採った論文と見送った論文を理由つきで残します。取り込みを元に戻すこともできます"
            }
            LibraryView::Glossary => {
                "決まった訳語。和訳・解説・要点・対訳で、一般の訳より優先して使います"
            }
            LibraryView::Tags => {
                "自分のタグとその説明。タグを選ぶと、そのタグを付けた論文（マイライブラリと共有された論文）を出します"
            }
            LibraryView::Connect => {
                "この Mac の LLM と、Claude Code・GitHub Copilot などの AI エージェントとのつながりを確かめ、設定します"
            }
            LibraryView::Groups => {
                "入っている共有グループ。グループを押すと、メンバー・リンク集と、そのグループに公開された論文・ツリー・系統図を見られます"
            }
        }
    }

    /// サイドバー・切り替えで印を付ける項目（論文グラフは Sheaf の中）
    fn nav(self) -> Self {
        match self {
            LibraryView::Graph | LibraryView::Research | LibraryView::Ask => LibraryView::Sheaves,
            LibraryView::Tags | LibraryView::Later | LibraryView::Visited | LibraryView::Pdf => {
                LibraryView::Mine
            }
            LibraryView::Groups => LibraryView::Shared,
            v => v,
        }
    }

    /// スマホの切り替えの群
    fn group(self) -> &'static str {
        match self {
            LibraryView::Home | LibraryView::Watch | LibraryView::Connect => "",
            LibraryView::Sheaves
            | LibraryView::Research
            | LibraryView::Graph
            | LibraryView::Ask => "Sheaf",
            LibraryView::Search
            | LibraryView::Mine
            | LibraryView::Tags
            | LibraryView::Later
            | LibraryView::Visited
            | LibraryView::Pdf => "論文",
            LibraryView::Shared | LibraryView::Groups | LibraryView::Glossary => "共有",
        }
    }
}

/// ページの外（アプリ本体）に頼む描画。
pub trait PageHost {
    /// HTML の入力欄 `field` を `rect` に重ね、重ねたら true
    fn overlay(
        &mut self,
        ui: &mut egui::Ui,
        field: crate::search_input::Field,
        rect: egui::Rect,
        text: &str,
        hint: &str,
    ) -> bool;
    /// 後で読むの一覧
    fn read_later(&mut self, ui: &mut egui::Ui);
    /// 管理者か（共有の取り消しを出す）
    fn is_admin(&self) -> bool;
    /// スマホの見出しの \u{E16C}（使えるときだけ出す）
    fn feedback_button(&mut self, ui: &mut egui::Ui);
}

/// サイドバーの一番上の行: 読んでいる論文の題名（長ければ省く）。開いていなければ「読む画面」。
fn reading_label(this: &SharedRef) -> String {
    const MAX_CHARS: usize = 18;
    let s = this.borrow();
    match &s.paper {
        crate::state::PaperStatus::Loaded { title, .. } if !title.trim().is_empty() => {
            let t: String = title.chars().take(MAX_CHARS).collect();
            if title.chars().count() > MAX_CHARS {
                format!("{t}…")
            } else {
                t
            }
        }
        _ => "読む画面".to_string(),
    }
}

/// PC のサイドバーの幅
const NAV_WIDTH: f32 = 176.0;
/// サイドバーの線と本文のあいだ
const GUTTER: f32 = 24.0;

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
        LibraryView::Graph => Some(s.library.nodes.len()),
        LibraryView::Mine => crate::mylib_view::count(),
        LibraryView::Groups => crate::groups_view::count(),
        LibraryView::Sheaves => crate::sheaf_view::count(),
        LibraryView::Watch => crate::watch_view::unseen(),
        _ => None,
    }
}

/// PC の左のサイドバー（論文の置き場所を、作業の流れの群ごとに並べる）。
fn sidebar(this: &SharedRef, ui: &mut egui::Ui, view: LibraryView) {
    let ctx = ui.ctx().clone();
    ui.spacing_mut().item_spacing.y = 2.0;
    // 論文を読んでいる途中なら、一番上からその論文に戻れる
    if this.borrow().paper_ref().is_some() {
        let reading = reading_label(this);
        if theme::nav_item(ui, "\u{E0E6}", &reading, None, false)
            .on_hover_text("読んでいる論文に戻ります（Esc）")
            .clicked()
        {
            close(this, &ctx);
        }
        ui.add_space(10.0);
    }
    let mut chosen = None;
    for v in LibraryView::ALL.into_iter().filter(|v| v.nav() == *v) {
        if theme::nav_item(
            ui,
            v.icon(),
            v.nav_label(),
            view_count(this, v),
            view.nav() == v,
        )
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
    crate::cleanup_view::close();
    {
        let mut s = this.borrow_mut();
        s.library.view = v;
        match v {
            LibraryView::Later => s.read_later.stale = true,
            LibraryView::Visited | LibraryView::Home => s.papers_stale = true,
            LibraryView::Mine | LibraryView::Tags | LibraryView::Shared => {
                crate::mylib_view::mark_stale();
            }
            LibraryView::Ask => crate::ask_view::mark_stale(),
            LibraryView::Watch => crate::watch_view::mark_stale(),
            LibraryView::Glossary => crate::glossary_view::mark_stale(),
            LibraryView::Connect => crate::connect_view::mark_stale(),
            LibraryView::Research => crate::research_view::mark_stale(),
            LibraryView::Groups => crate::discussion_view::mark_stale(),
            _ => {}
        }
    }
    if matches!(
        v,
        LibraryView::Shared | LibraryView::Home | LibraryView::Tags | LibraryView::Groups
    ) {
        refresh_shares(this, ctx);
    }
    if v == LibraryView::Sheaves {
        crate::sheaf_view::mark_changed(ctx);
    }
    if matches!(v, LibraryView::Groups | LibraryView::Sheaves) {
        // グループ・Sheaf の画面に出すツリー・系統図を読み直す
        refresh(this, ctx);
        crate::lineage_view::refresh_list(ctx);
    }
    ctx.request_repaint();
}

/// 見出しの右の切り替え（「手元の論文」「共有」の中）。
fn family_tabs(this: &SharedRef, ui: &mut egui::Ui, view: LibraryView) {
    let family = view.siblings();
    if family.is_empty() {
        return;
    }
    let labels: Vec<(LibraryView, String)> = family
        .iter()
        .map(|v| {
            let label = match view_count(this, *v).filter(|n| *n > 0) {
                Some(n) => format!("{} {n}", v.label()),
                None => v.label().to_string(),
            };
            (*v, label)
        })
        .collect();
    let options: Vec<(LibraryView, &str)> = labels.iter().map(|(v, l)| (*v, l.as_str())).collect();
    let mut picked = view;
    ui.add_space(8.0);
    if theme::segmented(ui, &mut picked, &options) {
        set_view(this, ui.ctx(), picked);
    }
}

fn tip(ui: &mut egui::Ui, key: &str, view: LibraryView, guided: bool) {
    // Sheaf の説明は一覧でだけ出す（1 つを開いたら、中身を先に見せる）
    if view == LibraryView::Sheaves && crate::sheaf_view::current_name().is_some() {
        return;
    }
    if guided || view.needs_tip() {
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(MAX_CONTENT_WIDTH));
            theme::first_time_tip(ui, key, view.description(), guided);
        });
    }
}

/// スマホの切り替え（折り返して全部見せる。横にはみ出さない）。
fn mobile_nav(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, view: LibraryView) {
    // 2 段にする: 上は群（ホーム・テーマ・論文・共有）、下はその群の画面。
    // 11 個を 1 行に並べて横にスクロールすると、端が切れて何があるか分からないため
    let ctx = ui.ctx().clone();
    let group_of = |v: LibraryView| {
        if v.group().is_empty() {
            "ホーム"
        } else {
            v.group()
        }
    };
    let groups: Vec<&'static str> = {
        let mut g: Vec<&'static str> = Vec::new();
        for v in LibraryView::ALL {
            let name = group_of(v);
            if !g.contains(&name) {
                g.push(name);
            }
        }
        g
    };
    let current = group_of(view);
    let mut picked = current;
    let options: Vec<(&'static str, &str)> = groups.iter().map(|g| (*g, *g)).collect();
    let mut chosen = None;
    if theme::segmented(ui, &mut picked, &options) && picked != current {
        chosen = LibraryView::ALL
            .into_iter()
            .find(|v| group_of(*v) == picked);
    }
    let in_group: Vec<LibraryView> = LibraryView::ALL
        .into_iter()
        .filter(|v| group_of(*v) == current)
        .collect();
    if in_group.len() > 1 {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for v in in_group {
                let selected = v == view.nav();
                let label = match view_count(this, v).filter(|&n| n > 0) {
                    Some(n) => format!("{} {} {n}", v.icon(), v.label()),
                    None => format!("{} {}", v.icon(), v.label()),
                };
                let text = RichText::new(label)
                    .size(crate::theme::body())
                    .color(if selected { p.on_accent } else { p.text });
                let button = egui::Button::new(text)
                    .fill(if selected { p.accent } else { p.card })
                    .stroke(egui::Stroke::new(1.0, p.card_stroke))
                    .corner_radius(egui::CornerRadius::same(16))
                    .min_size(egui::vec2(0.0, theme::min_touch()));
                if ui.add(button).clicked() && v != view {
                    chosen = Some(v);
                }
            }
        });
    }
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
    /// 見ているツリー（#100。0 は自分の「マイツリー」）
    pub tree_id: i64,
    /// 「👪 共有グループ」で開いているグループ（#106。None なら一覧）
    pub group: Option<i64>,
    /// ほかの人が共有したツリーを見ている（読むだけ）と、その持ち主
    pub read_only: bool,
    pub tree_owner: String,
    /// 自分のツリーと、共有されたツリー
    pub trees: Vec<paper_reader_shared::library::TreeInfo>,
    pub(crate) trees_loaded: bool,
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
    /// 選んだ論文（その枝の外を薄くする。#78）
    pub focus: Option<String>,
    /// 開いたときに検索欄にフォーカスを移す
    pub focus_input: bool,
    /// 引用グラフ
    pub graph: crate::paper_graph_view::GraphState,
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
    // LLM 連携はライブラリの外から開く画面。次に「論文ライブラリ」を開いたときは、ホームから始める
    if this.borrow().library.view == LibraryView::Connect {
        this.borrow_mut().library.view = LibraryView::Home;
    }
    this.borrow_mut().library.open = false;
    dom::set_library_open(false);
    ctx.request_repaint();
}

pub fn refresh(this: &SharedRef, ctx: &egui::Context) {
    this.borrow_mut().library.loading = true;
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let tree = this.borrow().library.tree_id;
        let result = crate::api::fetch_library(tree).await;
        // ツリーの一覧も読み直す（論文の数・共有の状態が変わるため）
        let trees = crate::api::fetch_trees().await;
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
                    l.read_only = r.read_only;
                    l.tree_owner = r.owner;
                }
                Err(e) => {
                    // 見ていたツリーが消えた・共有をやめられたときは、自分のマイツリーに戻す
                    if l.tree_id != 0 {
                        l.tree_id = 0;
                        l.read_only = false;
                    }
                    l.error = Some(e);
                }
            }
            if let Ok(t) = trees {
                l.trees = t.trees;
                l.trees_loaded = true;
            }
        }
        ctx.request_repaint();
    });
}

/// 「論文を探す」を開いて、すぐ書けるようにする。
pub fn open_search(this: &SharedRef, ctx: &egui::Context) {
    open(this, ctx);
    set_view(this, ctx, LibraryView::Search);
    this.borrow_mut().library.focus_input = !dom::is_mobile();
}

/// 「LLM 連携」を開く（右上のボタン）。
pub fn open_connect(this: &SharedRef, ctx: &egui::Context) {
    open(this, ctx);
    set_view(this, ctx, LibraryView::Connect);
}

/// ライブラリを論文グラフで開き、`id` の論文を出して選び、引用を広げる。
pub fn open_graph(this: &SharedRef, ctx: &egui::Context, id: &str, title: &str) {
    this.borrow_mut().library.view = LibraryView::Graph;
    open(this, ctx);
    crate::paper_graph_view::show_paper(this, ctx, id, title, true);
}

/// 論文を開いて、読む画面に戻る（arXiv・bioRxiv・medRxiv・ChemRxiv）。
fn open_paper(this: &SharedRef, ctx: &egui::Context, id: &str) {
    close(this, ctx);
    // PDF（pdf-<番号>）は自分の PDF から開く（#113）
    state::open_by_id(this, ctx, id);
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

/// 論文・PDF を公開する（範囲は `req.groups`。空なら全員。同じものなら範囲・ひとことを変える）。
pub fn publish(this: &SharedRef, ctx: &egui::Context, req: SharePut) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::put_share(&req).await {
            Ok(()) => {
                let scope = if req.groups.is_empty() {
                    "全員に"
                } else {
                    "選んだ共有グループに"
                };
                state::toast(
                    &this,
                    &ctx,
                    format!(
                        "「{}」を{scope}公開しました（論文ライブラリの「共有された論文」に並びます）",
                        req.title
                    ),
                    false,
                )
            }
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
pub(crate) fn open_shared_pdf(this: &SharedRef, ctx: &egui::Context, key: String) {
    close(this, ctx);
    state::open_shared_pdf(
        this,
        ctx,
        paper_reader_shared::share::PdfShareTarget {
            key,
            page: None,
            quote: String::new(),
        },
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
    search_with(this, ctx, prompt, false);
}

/// 入力をそのまま検索語にして探す（引用の題名で探すときなど。LLM は使わない）。
pub fn search_direct(this: &SharedRef, ctx: &egui::Context, query: &str) {
    crate::search_input::set_value(crate::search_input::Field::Library, query);
    open(this, ctx);
    search_with(this, ctx, query, true);
}

fn search_with(this: &SharedRef, ctx: &egui::Context, prompt: &str, force_direct: bool) {
    let prompt = paper_reader_shared::normalize_whitespace(prompt);
    if prompt.is_empty() {
        return;
    }
    // URL・arXiv ID: arXiv はその論文 1 本を結果に出し（AI のキーワード作りは飛ばす）、ほかの論文の URL はそのまま開く
    let is_doi = paper_reader_shared::biblio::clean_doi(&prompt).is_some();
    let kind = paper_reader_shared::library::classify_prompt(&prompt);
    if !is_doi && let paper_reader_shared::library::PromptKind::OpenUrl(url) = &kind {
        close(this, ctx);
        state::open_paper(this, ctx, url.clone());
        return;
    }
    // LLM をオフにしていれば（#88）、入力した語でそのまま探す
    let source = this.borrow().library.source;
    let direct = force_direct
        || is_doi
        // 日本語の文献は、入れた日本語のまま探す（英語のキーワードにしない）
        || matches!(source, SearchSource::Jstage | SearchSource::Cinii)
        || matches!(kind, paper_reader_shared::library::PromptKind::Arxiv(_))
        || !this.borrow().features.search_llm;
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
pub(crate) fn put_node(this: &SharedRef, ctx: &egui::Context, mut req: LibraryPut) {
    // 共有されたツリーは読むだけ（#100）。いちばん上に入れるときは、見ているツリーに入れる
    {
        let s = this.borrow();
        if s.library.read_only {
            drop(s);
            this.borrow_mut().library.notice =
                Some("共有されたツリーは読むだけです。自分のツリーに切り替えてください".into());
            return;
        }
        if req.parent_id.is_none() && req.tree_id == 0 {
            req.tree_id = s.library.tree_id;
        }
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::put_library(&req).await {
            Ok(()) => {
                let mut s = this.borrow_mut();
                let l = &mut s.library;
                l.notice = None;
            }
            Err(e) => this.borrow_mut().library.notice = Some(e),
        }
        refresh(&this, &ctx);
    });
}

/// 論文とその下の論文を別のツリーへ移す。
fn move_to_tree(this: &SharedRef, ctx: &egui::Context, id: String, tree: i64) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::move_to_tree(&id, tree).await {
            Ok(()) => this.borrow_mut().library.notice = None,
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
    /// 無料で読める版の PDF を取り込んで開く（DOI）
    ImportDoi(String),
    Remove(String),
    AutoSearch(String),
    InvestigateTop(String),
    /// ツリーを Markdown でクリップボードに入れる（共有）
    CopyTree,
    /// 論文グラフを PNG で保存する（#78・#81）
    SaveGraphPng,
    /// 論文グラフの選んだ点だけを PNG で保存する（#90）
    SavePickedPng,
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
    /// 論文とその下の論文を別のツリーへ移す（#100）
    MoveToTree(String, i64),
}

/// 検索の例（ホームで押すとそのまま探す）
const EXAMPLES: [&str; 3] = [
    "脚ロボットの強化学習",
    "言語指示でロボットアームを動かす",
    "拡散モデルで動作計画",
];

thread_local! {
    /// 論文検索で LLM を使うか（#88。描くたびに設定から写す。自動調査のボタンを出すかに使う）
    static SEARCH_LLM: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

fn search_llm_on() -> bool {
    SEARCH_LLM.with(std::cell::Cell::get)
}

/// 全画面のページ。
pub fn page(this: &SharedRef, ui: &mut egui::Ui, host: &mut dyn PageHost) {
    let p = theme::palette(ui.ctx());
    let ctx = ui.ctx().clone();
    let mobile = dom::is_mobile();
    SEARCH_LLM.with(|c| c.set(this.borrow().features.search_llm));

    let (view, tree_count, loading) = {
        let s = this.borrow();
        (s.library.view, s.library.nodes.len(), s.library.loading)
    };
    if !this.borrow().library.shares_loaded {
        refresh_shares(this, &ctx);
    }
    // キーボードが出ているあいだは、下の入力欄が見えるように切り替えと説明をたたむ（#115）
    let compact = paper_reader_shared::chrome::compact_nav(
        mobile,
        dom::keyboard_open(),
        matches!(view, LibraryView::Search | LibraryView::Home),
    );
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
                RichText::new(if view == LibraryView::Connect {
                    format!("{} {}", view.icon(), view.label())
                } else {
                    "\u{E758} 論文ライブラリ".into()
                })
                // 「戻る」と 💬 の間の 1 行に収める
                .size(theme::with_text_scale_up_to(1.0, theme::title))
                .strong()
                .color(p.strong),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                host.feedback_button(ui);
            });
        });
        ui.add_space(6.0);
        // LLM 連携は切り替えのどこにも入らない（読む画面の上から直接開く）
        if !compact && view != LibraryView::Connect {
            mobile_nav(this, ui, &p, view);
            ui.add_space(6.0);
        }
    } else {
        // PC は左のサイドバーで見るものを選び、右に一覧・詳しい情報を出す
        egui::Panel::left("library-nav")
            .resizable(false)
            .exact_size(NAV_WIDTH * theme::text_scale().max(1.0))
            .show_separator_line(true)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 14,
                ..egui::Margin::ZERO
            }))
            .show(ui, |ui| {
                // 低いウィンドウでも下の項目まで届くように（#120）
                egui::ScrollArea::vertical()
                    .id_salt("library_nav_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| sidebar(this, ui, view));
            });
        // 本文が区切り線にくっつかないように空ける
        egui::Panel::left("library-gutter")
            .resizable(false)
            .exact_size(GUTTER)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |_| {});
    }
    let view = this.borrow().library.view;
    // 見出し（現在地）と 1 行の説明。スマホは上の切り替えで今の場所が分かるので、見出しは出さず説明だけにする
    // 画面の説明は初めて来たときだけ出す（毎回の灰色の一行は、慣れると中身を埋もれさせる）
    let guided = this.borrow().features.guided;
    let tip_key = format!("library.{view:?}");
    if mobile {
        // 論文グラフの説明はグラフの下に出す（上に置くとグラフが低くなる。#116）
        if !compact && view != LibraryView::Graph {
            tip(ui, &tip_key, view, guided);
        }
    } else {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("{} {}", view.icon(), view.nav().nav_label()))
                    .size(crate::theme::heading())
                    .strong()
                    .color(p.strong),
            );
            family_tabs(this, ui, view);
        });
        ui.add_space(10.0);
        tip(ui, &tip_key, view, guided);
    }
    let (error, notice) = {
        let s = this.borrow();
        (s.library.error.clone(), s.library.notice.clone())
    };
    for msg in [error, notice].into_iter().flatten() {
        crate::app::notice(ui, &p, &msg);
        ui.add_space(6.0);
    }
    if loading && tree_count == 0 && view == LibraryView::Graph {
        ui.spinner();
    }

    // 検索欄はスクロールの外に置く（入力中に動かないように）
    if matches!(view, LibraryView::Search | LibraryView::Home) {
        prompt_bar(this, ui, &p, host);
        ui.add_space(8.0);
    }

    let mut actions = Vec::new();
    if view == LibraryView::Graph {
        // Sheaf に戻る・論文グラフと系統図を切り替える
        ui.horizontal_wrapped(|ui| {
            let back = crate::sheaf_view::current_name();
            let label = format!("← {}", back.as_deref().unwrap_or("Sheaf"));
            if theme::subtle_button(ui, &label)
                .on_hover_text("Sheaf の画面に戻ります")
                .clicked()
            {
                actions.push(Action::SetView(LibraryView::Sheaves));
            }
            crate::lineage_view::mode_switch(ui);
        });
        ui.add_space(6.0);
    }
    if view == LibraryView::Graph && crate::lineage_view::is_active() {
        crate::lineage_view::page(this, ui, &p, &mut actions);
    } else if view == LibraryView::Graph && mobile {
        // スマホは操作の行が何段にも折り返して、グラフが画面の下へ押し出される（#116）。
        // グラフを先に置き、操作と詳しい情報はその下にして、ページごとスクロールする
        let height = paper_reader_shared::chrome::mobile_graph_height(ui.available_height());
        egui::ScrollArea::vertical()
            .id_salt("library_graph_mobile")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                crate::paper_graph_view::canvas(this, ui, &p, height, false);
                ui.add_space(8.0);
                theme::first_time_tip(ui, &tip_key, view.description(), guided);
                crate::paper_graph_view::details(this, ui, &p, &mut actions);
                ui.add_space(8.0);
                crate::paper_graph_view::header(this, ui, &p, &mut actions);
                ui.add_space(8.0);
                trail_section(&this.borrow(), ui, &p, &mut actions);
                ui.add_space(24.0);
            });
    } else if view == LibraryView::Graph {
        // グラフはドラッグで動かすので、ウィンドウが十分高ければスクロールの外に置く（低いときは #120）
        crate::graph_page::show(
            ui,
            "library_graph",
            &mut actions,
            &mut |ui, actions| crate::paper_graph_view::header(this, ui, &p, actions),
            &mut |ui, height, wheel| {
                crate::paper_graph_view::canvas(this, ui, &p, height, wheel);
            },
            &mut |ui, actions| {
                ui.set_max_width(ui.available_width().min(MAX_CONTENT_WIDTH));
                crate::paper_graph_view::details(this, ui, &p, actions);
                ui.add_space(8.0);
                trail_section(&this.borrow(), ui, &p, actions);
                ui.add_space(24.0);
            },
        );
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("library_scroll", view as u8))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let limit = if view == LibraryView::Sheaves && crate::sheaf_view::wants_width() {
                    TABLE_WIDTH
                } else {
                    MAX_CONTENT_WIDTH
                };
                let width = ui.available_width().min(limit);
                ui.set_max_width(width);
                match view {
                    LibraryView::Home => home_view(this, ui, &p, &mut actions),
                    LibraryView::Search => search_view(this, ui, &p, &mut actions),
                    LibraryView::Later => host.read_later(ui),
                    LibraryView::Pdf => crate::pdf_view::list_ui(this, ui, &p),
                    LibraryView::Shared => shared_view(this, ui, &p, host.is_admin(), &mut actions),
                    LibraryView::Visited => visited_view(this, ui, &p, &mut actions),
                    LibraryView::Graph => {}
                    LibraryView::Mine => crate::mylib_view::mine_view(this, ui, &p, host),
                    LibraryView::Tags => crate::mylib_view::tags_view(this, ui, &p),
                    LibraryView::Ask => crate::ask_view::page(this, ui, &p),
                    LibraryView::Watch => crate::watch_view::page(this, ui, &p),
                    LibraryView::Glossary => crate::glossary_view::page(ui, &p),
                    LibraryView::Research => crate::research_view::page(this, ui, &p),
                    LibraryView::Connect => {
                        crate::connect_view::page(this, ui, &p);
                        if crate::ai_import_view::take_open_graph() {
                            actions.push(Action::SetView(LibraryView::Graph));
                        }
                    }
                    LibraryView::Groups => crate::groups_view::page(this, ui, &p, &mut actions),
                    LibraryView::Sheaves => crate::sheaf_view::page(this, ui, &p, &mut actions),
                }
                ui.add_space(24.0);
            });
    }

    for action in actions {
        match action {
            Action::Open(id) => open_paper(this, &ctx, &id),
            Action::Investigate(_) | Action::InvestigateTop(_) if !search_llm_on() => {
                this.borrow_mut().share_message = Some((
                    false,
                    "論文検索の LLM がオフなので、自動調査は使えません（\u{E272} でオンにできます）"
                        .into(),
                ));
            }
            Action::Investigate(job) => run_investigations(this, &ctx, vec![job]),
            Action::AddLater(req) => state::add_read_later(this, &ctx, req),
            Action::AddToTree(req) => put_node(this, &ctx, req),
            Action::ImportDoi(doi) => import_doi(this, &ctx, doi),
            Action::Remove(_) | Action::AutoSearch(_) | Action::MoveToTree(..)
                if this.borrow().library.read_only =>
            {
                this.borrow_mut().library.notice =
                    Some("共有されたツリーは読むだけです。自分のツリーに切り替えてください".into());
            }
            Action::MoveToTree(id, tree) => move_to_tree(this, &ctx, id, tree),
            Action::Remove(id) => remove_node(this, &ctx, id),
            Action::AutoSearch(id) => auto_search(this, &ctx, id),
            Action::CopyTree => state::copy_library_tree(this, &ctx),
            Action::SaveGraphPng => {
                let msg = crate::paper_graph_view::save_png(this, false);
                this.borrow_mut().share_message = Some(msg);
            }
            Action::SavePickedPng => {
                let msg = crate::paper_graph_view::save_png(this, true);
                this.borrow_mut().share_message = Some(msg);
            }
            Action::Focus(id) => this.borrow_mut().library.focus = id,
            Action::InvestigateTop(scope) => investigate_top(this, &ctx, &scope),
            Action::Publish(req) => crate::publish_dialog::open(req),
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
    let (busy, mut source, openalex, jstage, cinii) = {
        let s = this.borrow();
        let (openalex, jstage, cinii) = match &s.health {
            state::HealthStatus::Ok(h) => (h.openalex, h.jstage, h.cinii),
            _ => (false, false, false),
        };
        let l = &s.library;
        (l.making_queries, l.source, openalex, jstage, cinii)
    };
    let mut submit = crate::search_input::take_submitted(Field::Library) && !text.trim().is_empty();
    ui.horizontal(|ui| {
        let scale = theme::text_scale().max(1.0);
        let (button_width, height) = (72.0 * scale, 36.0 * scale);
        let width = ui.available_width().min(MAX_CONTENT_WIDTH) - button_width - 8.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let hint = if dom::is_mobile() {
            PROMPT_HINT_SHORT
        } else {
            PROMPT_HINT
        };
        let placed = host.overlay(ui, Field::Library, rect, &text, hint);
        if placed && std::mem::take(&mut this.borrow_mut().library.focus_input) {
            crate::search_input::focus(Field::Library);
        }
        ui.scope(|ui| {
            ui.set_min_size(egui::vec2(button_width, height));
            let hint = if text.trim().is_empty() {
                "文章を入れると押せます"
            } else if search_llm_on() {
                "LLM が文章から検索キーワードを作って探します"
            } else {
                "入力した語でそのまま探します（論文検索の LLM はオフ）"
            };
            if theme::primary_button(ui, "\u{E30C} 探す", !text.trim().is_empty() && !busy)
                .on_hover_text(hint)
                .on_disabled_hover_text(hint)
                .clicked()
            {
                submit = true;
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("探す先:")
                .size(crate::theme::body())
                .color(p.text),
        );
        let mut options = vec![(SearchSource::Arxiv, "arXiv")];
        if openalex {
            options.push((SearchSource::Openalex, "全分野（bioRxiv・学術誌も）"));
        }
        if jstage {
            options.push((SearchSource::Jstage, "J-STAGE"));
        }
        if cinii {
            options.push((SearchSource::Cinii, "CiNii"));
        }
        if options.len() > 1 && theme::segmented(ui, &mut source, &options) {
            this.borrow_mut().library.source = source;
        } else if options.len() == 1 {
            ui.label(
                RichText::new("arXiv")
                    .size(crate::theme::body())
                    .color(p.text),
            );
        }
    });
    // どちらも、使っていることを示すのが利用の条件
    let credit = match source {
        SearchSource::Jstage => "Powered by J-STAGE",
        SearchSource::Cinii => "CiNii Research（国立情報学研究所）の検索を使っています",
        _ => "",
    };
    if !credit.is_empty() {
        ui.label(
            RichText::new(credit)
                .size(crate::theme::caption())
                .color(p.weak),
        );
    }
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
        ui.label(
            RichText::new("例で探す:")
                .size(crate::theme::body())
                .color(p.weak),
        );
        for ex in EXAMPLES {
            let button =
                egui::Button::new(RichText::new(ex).size(crate::theme::body()).color(p.accent))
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
                    .size(crate::theme::body())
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
                    "集める: 「＋ 後で読む」で積み、「Sheaf」にテーマごとにまとめる",
                ),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(n)
                            .size(crate::theme::body())
                            .strong()
                            .color(p.accent),
                    );
                    ui.label(RichText::new(text).size(crate::theme::body()).color(p.text));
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
                if theme::quiet_button(ui, "すべて見る →").clicked() {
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
                    egui::Label::new(
                        RichText::new(title)
                            .size(crate::theme::body())
                            .strong()
                            .color(p.strong),
                    )
                    .sense(egui::Sense::click()),
                )
                .mark_button()
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.label(
                RichText::new(meta)
                    .size(crate::theme::caption())
                    .color(p.text),
            );
            if r.clicked()
                && let Some(a) = action
            {
                actions.push(a);
            }
        });
        ui.add_space(4.0);
    };

    section(ui, "\u{E1A0} 続きから", LibraryView::Visited, actions);
    if visited.is_empty() {
        ui.label(
            RichText::new("まだ論文を開いていません")
                .size(crate::theme::body())
                .color(p.weak),
        );
    }
    for paper in &visited {
        let mut meta = crate::app::format_time(paper.last_opened_at);
        if paper.bookmarked {
            meta.push_str("・\u{E3E2} 付箋の位置から");
        }
        // PDF（pdf-<番号>）も open_by_id が自分の PDF から開く（#113）
        row(
            ui,
            &paper.title,
            meta,
            Some(Action::Open(paper.id.clone())),
            actions,
        );
    }
    ui.add_space(8.0);

    section(
        ui,
        &format!("\u{E010} 後で読む（{}）", s.read_later.items.len()),
        LibraryView::Later,
        actions,
    );
    if s.read_later.items.is_empty()
        && theme::empty_state(
            ui,
            "\u{E010}",
            "気になった論文を積んでおけます",
            "検索結果の「＋ 後で読む」で、ここに積みます",
            Some("論文を探す →"),
        )
    {
        actions.push(Action::SetView(LibraryView::Search));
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
    section(
        ui,
        "\u{E4D6} 新しく共有された論文",
        LibraryView::Shared,
        actions,
    );
    if shared.is_empty() {
        ui.label(
            RichText::new(
                "論文を開いて \u{E2E2} →「\u{E4D6} 公開する」で、ほかの人に知らせられます",
            )
            .size(crate::theme::body())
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
            theme::empty_state(
                ui,
                "\u{E4D6}",
                "まだ共有された論文はありません",
                "論文を開いて \u{E2E2} →「\u{E4D6} 公開する」を選ぶと、ここに並びます",
                None,
            );
        }
        return;
    }
    crate::theme::notice(
        ui,
        "公開を取り消しても、すでに開いた人の手元の論文・PDF は消えません（取り消した後は新しく開けなくなります）",
    );
    ui.add_space(6.0);
    let query =
        crate::list_search::field(ui, p, "shared", "題名・著者・公開した人・ひとことで探す");
    ui.add_space(4.0);
    let total = listed.len();
    let listed: Vec<&SharedEntry> = listed
        .into_iter()
        .filter(|e| {
            let authors = e.authors.join(" ");
            paper_reader_shared::listing::matches_query(
                &[&e.title, &authors, &e.owner, &e.note, &e.ref_id],
                &query,
            )
        })
        .collect();
    crate::list_search::count_label(ui, p, listed.len(), total);
    if listed.is_empty() {
        ui.label(
            RichText::new("条件に合う論文はありません")
                .size(crate::theme::body())
                .color(p.weak),
        );
    }
    for e in listed {
        theme::card(ui, |ui| {
            let title = ui
                .add(
                    egui::Label::new(
                        RichText::new(&e.title)
                            .size(crate::theme::body())
                            .strong()
                            .color(p.strong),
                    )
                    .sense(egui::Sense::click()),
                )
                .mark_button()
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if title.clicked() && can_open_shared(e) {
                actions.push(open_shared_action(e));
            }
            if !e.authors.is_empty() {
                ui.label(
                    RichText::new(crate::app::authors_line(&e.authors))
                        .size(crate::theme::caption())
                        .color(p.text),
                );
            }
            ui.horizontal_wrapped(|ui| {
                let kind = match e.kind {
                    PublishKind::Paper => paper_reader_shared::paper_source_name(&e.ref_id),
                    PublishKind::Pdf => "PDF",
                };
                theme::chip(ui, kind, p.accent, p.accent_soft);
                // グループだけに公開したものは、そのグループの名前を出す（#101）
                for g in &e.groups {
                    theme::chip(
                        ui,
                        &format!("\u{E4D6} {g}"),
                        p.ok,
                        p.ok.gamma_multiply(0.12),
                    );
                }
                share_state_chips(ui, p, e);
                ui.label(
                    RichText::new(format!(
                        "{} さんが公開・{}",
                        e.owner,
                        crate::app::format_time(e.created_at)
                    ))
                    .size(crate::theme::caption())
                    .color(p.text),
                );
            });
            if !e.note.is_empty() {
                ui.label(
                    RichText::new(format!("\u{E16C} {}", e.note))
                        .size(crate::theme::body())
                        .color(p.text),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if theme::primary_button(ui, "読む", can_open_shared(e)).clicked() {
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
                // 破壊的な操作は「…」の中（ほかの操作と並べると押し間違えやすい）
                if e.mine || admin {
                    theme::more_menu(ui, |ui| {
                        if theme::confirm_button(
                            ui,
                            ("unpublish", e.id),
                            if e.mine {
                                "公開を取り消す"
                            } else {
                                "公開を取り消す（Webアプリのアドミン）"
                            },
                            "本当に取り消す",
                            "一覧から外し、新しく開けないようにします。",
                            true,
                        ) {
                            actions.push(Action::Unpublish(e.id));
                            ui.close();
                        }
                    });
                }
            });
            // 自分のタグ（#73。共有しても自分にだけ見える）
            let key = crate::mylib_view::share_key(e);
            crate::mylib_view::tag_row(ui, p, &key);
            crate::note_view::note_box(ui, p, &key, false);
        });
        ui.add_space(6.0);
    }
}

/// 中身を開ける共有か（題名だけの共有は、公開した本人だけ）。
pub fn can_open_shared(e: &SharedEntry) -> bool {
    !e.meta_only || e.mine || e.kind == PublishKind::Paper
}

/// 共有の期限・題名だけ・開いた人の数。
fn share_state_chips(ui: &mut egui::Ui, p: &Palette, e: &SharedEntry) {
    if e.meta_only {
        theme::chip(ui, "題名だけ", p.weak, p.accent_soft).on_hover_text(
            "PDF の中身は渡さない共有です。読みたいときは公開した人に頼んでください",
        );
    }
    if let Some(t) = e.expires_at {
        let over = t <= (js_sys::Date::now() / 1000.0) as i64;
        let text = if over {
            "期限切れ".to_string()
        } else {
            format!("{} まで", crate::app::format_time(t))
        };
        theme::chip(ui, &text, p.weak, p.accent_soft);
    }
    if let Some(n) = e.viewers {
        theme::chip(ui, &format!("{n} 人が開いた"), p.weak, p.accent_soft);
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
        drop(s);
        crate::paper_qr::received_card(this, ui, p);
        if theme::subtle_button(ui, "\u{E10E} QR で論文を受け取る")
            .on_hover_text(
                "別の Yomu の「共有」→「QR で見せる」の QR を、カメラで続けて読みます。論文と、送った人のタグ・メモを受け取れます",
            )
            .clicked()
        {
            crate::qr_scan::start_paper(ui.ctx());
        }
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
                    .size(crate::theme::body())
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
                ui.label(RichText::new(text).size(crate::theme::body()).color(p.text));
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
                RichText::new(if paper_reader_shared::biblio::clean_doi(&l.prompt).is_some() {
                    "この DOI の論文は見つかりませんでした。番号が合っているかを確かめてください。"
                } else if l.source == SearchSource::Arxiv {
                    "見つかりませんでした。言い方を変えるか、探す先を「全分野」にしてみてください。"
                } else {
                    "見つかりませんでした。言い方を変えてみてください。"
                })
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
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        let left = l
            .hits
            .iter()
            .filter(|h| {
                !l.investigations
                    .contains_key(&inv_key(SEARCH_SCOPE, &h.item.id))
            })
            .count();
        if investigate_button(ui, running, left) {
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

/// `left` は、まだ読んでいない論文の数。
fn investigate_button(ui: &mut egui::Ui, running: bool, left: usize) -> bool {
    // LLM をオフにしていれば（#88）出さない
    if !search_llm_on() {
        return false;
    }
    if running {
        ui.spinner();
        ui.label(RichText::new("AI が読んでいます…").size(crate::theme::body()));
        return false;
    }
    let n = left.min(INVESTIGATE_BATCH);
    if n == 0 {
        return false;
    }
    let label = if left > n {
        format!("\u{E79E} AI が上位 {n} 件を読む")
    } else {
        format!("\u{E79E} AI が {n} 件を読む")
    };
    theme::subtle_button(ui, &label)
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
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                )
                .sense(egui::Sense::click()),
            )
            .mark_button()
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
        ui.label(
            RichText::new(meta.join("・"))
                .size(crate::theme::caption())
                .color(p.text),
        );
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
                            .size(crate::theme::caption())
                            .color(p.text),
                    );
                });
            }
            Some(InvState::Failed(e)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("AI が読めませんでした: {e}"))
                            .size(crate::theme::caption())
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
                ui.label(RichText::new(text).size(crate::theme::body()).color(p.text));
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if open {
                                "概要を閉じる"
                            } else {
                                "概要をすべて読む"
                            })
                            .size(crate::theme::caption())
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
                ui.label(
                    RichText::new(&item.summary)
                        .size(crate::theme::body())
                        .color(p.text),
                );
            }
        }
        ui.horizontal_wrapped(|ui| {
            if openable {
                if theme::primary_button(ui, "読む", true).clicked() {
                    actions.push(Action::Open(item.id.clone()));
                }
            } else if !item.link.is_empty() {
                ui.hyperlink_to(RichText::new("外部のページで開く ↗").size(crate::theme::body()), &item.link);
            }
            open_version(ui, item, actions);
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
                    theme::chip(ui, "論文グラフにあり", p.ok, p.ok.gamma_multiply(0.15));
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
                    if let Some(parent) = add_menu(ui, "\u{EB58} 論文グラフに追加 ▾", c.nodes, &HashSet::new())
                    {
                        actions.push(Action::AddToTree(put_from_item(item, parent.as_deref())));
                    }
                }
            }
            // あまり使わない操作は「…」にまとめる
            theme::more_menu(ui, |ui| {
                if openable
                    && inv.is_none()
                    && search_llm_on()
                    && ui
                        .button("\u{E79E} AI がこの論文を読む")
                        .on_hover_text("LLM が概要を読んで関連度と要点をまとめます")
                        .clicked()
                {
                    actions.push(Action::Investigate(job()));
                    ui.close();
                }
                if openable
                    && ui
                        .button("\u{E4D6} 公開する…")
                        .on_hover_text("「共有された論文」に並べます。全員か、選んだ共有グループだけに公開できます")
                        .clicked()
                {
                    actions.push(Action::Publish(SharePut {
                        kind: PublishKind::Paper,
                        ref_id: item.id.clone(),
                        title: item.title.clone(),
                        authors: item.authors.clone(),
                        note: String::new(),
                        listed: true,
                        groups: vec![],
                        days: None,
                        meta_only: false,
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

/// 無料で読める版（DOI で引いたとき）への入口。
fn open_version(ui: &mut egui::Ui, item: &SearchItem, actions: &mut Vec<Action>) {
    if item.id.is_empty() && item.importable {
        if theme::primary_button(ui, "PDF を取り込んで読む", true)
            .on_hover_text("無料で公開されている版の PDF を自分の PDF に加えて開きます")
            .clicked()
        {
            actions.push(Action::ImportDoi(item.doi.clone()));
        }
    } else if item.id.is_empty() && !item.oa_link.is_empty() {
        ui.hyperlink_to(
            RichText::new("無料で読める版 ↗").size(crate::theme::body()),
            &item.oa_link,
        )
        .on_hover_text("PDF を保存して「PDF」からアップロードすると、この画面で読めます");
    }
}

/// 無料で読める版の PDF を取り込んで開く。
fn import_doi(this: &SharedRef, ctx: &egui::Context, doi: String) {
    let (this, ctx) = (this.clone(), ctx.clone());
    state::toast(&this, &ctx, "PDF を取り込んでいます…", false);
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::import_doi(&doi).await {
            Ok(item) => {
                crate::pdf_view::mark_list_stale();
                close(&this, &ctx);
                state::open_pdf(&this, &ctx, item);
            }
            Err(e) => state::toast(&this, &ctx, e, true),
        }
    });
}

fn put_from_item(item: &SearchItem, parent: Option<&str>) -> LibraryPut {
    LibraryPut {
        paper_id: item.id.clone(),
        parent_id: parent.map(str::to_string),
        title: item.title.clone(),
        authors: item.authors.clone(),
        summary: item.summary.clone(),
        tree_id: 0,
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
                    .size(crate::theme::caption())
                    .strong()
                    .color(p.accent),
            );
            ui.label(
                RichText::new(&r.points)
                    .size(crate::theme::body())
                    .color(p.text),
            );
            if !r.reason.is_empty() {
                ui.label(
                    RichText::new(format!("関連: {}", r.reason))
                        .size(crate::theme::caption())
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
            ui.label(RichText::new("この論文の下に:").size(crate::theme::caption()));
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

/// 論文グラフの下の「読み進めた道すじ」（#72。保存しない）。押すとその論文へ、arXiv の論文は「＋ 論文グラフへ」で保存できる。
pub(crate) fn trail_section(
    s: &state::Shared,
    ui: &mut egui::Ui,
    p: &Palette,
    actions: &mut Vec<Action>,
) {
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
                "\u{E39C} 読み進めた道すじ（{} 本。保存しない）",
                trail.nodes().len()
            ))
            .strong()
            .color(p.strong),
        );
        crate::trail_view::legend(ui, p);
        ui.add_space(4.0);
        let mut adds = Vec::new();
        let clicked = crate::trail_view::tree(ui, p, trail, |ui, i| {
            let node = &trail.nodes()[i];
            let Some(id) = paper_reader_shared::library::arxiv_base_id(&node.id) else {
                return;
            };
            if saved.contains(id) {
                ui.label(
                    RichText::new("\u{EB58} 論文グラフにあり")
                        .size(crate::theme::caption())
                        .color(p.ok),
                );
                return;
            }
            if ui
                .small_button("＋ 論文グラフへ")
                .on_hover_text("論文グラフに保存します（元の論文が保存してあれば、その下に）")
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
                    tree_id: 0,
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

/// 論文グラフで選んだ、保存した論文のカード（#81。読む・選ぶ・自動サーチ・親を変える・外す と、自動サーチ論文の調査）。
pub(crate) fn tree_node_card(
    s: &state::Shared,
    ui: &mut egui::Ui,
    p: &Palette,
    id: &str,
    actions: &mut Vec<Action>,
) {
    let l = &s.library;
    let Some(node) = l.nodes.iter().find(|n| n.paper_id == id) else {
        return;
    };
    let suggestions = l.suggestions.iter().filter(|sg| sg.parent_id == id).count();
    tree_row(
        ui,
        p,
        l,
        node,
        RowState {
            leaf: is_leaf(&l.nodes, id),
            has_suggestions: suggestions > 0,
            visited: s.trail.visited(id),
            focused: l.focus.as_deref() == Some(id),
        },
        actions,
    );
    if suggestions == 0 {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "自動サーチ論文 {suggestions} 本（グラフの点線の先。点を選ぶと調査・追加できます）"
            ))
            .size(crate::theme::caption())
            .color(p.accent),
        );
        let pending = l
            .suggestions
            .iter()
            .any(|sg| sg.parent_id == id && sg.investigation.is_none());
        if pending && investigate_button(ui, l.investigating.contains(id), INVESTIGATE_BATCH) {
            actions.push(Action::InvestigateTop(id.to_string()));
        }
    });
}

/// 論文グラフで選んだ自動サーチ論文のカード（#81。`key` はグラフの点のキー）。
pub(crate) fn suggestion_card(
    s: &state::Shared,
    ui: &mut egui::Ui,
    p: &Palette,
    parent: &str,
    key: &str,
    actions: &mut Vec<Action>,
) {
    let l = &s.library;
    let found = match key.strip_prefix("sugg:") {
        Some(rest) => rest
            .rsplit_once('#')
            .and_then(|(_, k)| k.parse::<usize>().ok())
            .and_then(|k| l.suggestions.get(k)),
        None => l.suggestions.iter().find(|sg| {
            sg.parent_id == parent
                && paper_reader_shared::library::arxiv_base_id(&sg.item.id).unwrap_or(&sg.item.id)
                    == key
        }),
    };
    let Some(sg) = found else {
        return;
    };
    let later: HashSet<&str> = s.read_later.items.iter().map(|i| i.id.as_str()).collect();
    let local = l.investigations.get(&inv_key(parent, &sg.item.id));
    let done = sg.investigation.clone().map(InvState::Done);
    let inv = match (&done, local) {
        (Some(d), _) => Some(d),
        (None, Some(InvState::Done(_))) | (None, None) => None,
        (None, Some(other)) => Some(other),
    };
    ui.label(
        RichText::new("自動サーチ論文")
            .size(crate::theme::caption())
            .color(p.accent),
    );
    paper_card(
        ui,
        p,
        &sg.item,
        Some(&sg.query),
        inv,
        CardCtx {
            scope: parent,
            in_tree: false,
            later: later.contains(sg.item.id.as_str()),
            nodes: &l.nodes,
            default_parent: l.nodes.iter().find(|n| n.paper_id == parent),
        },
        actions,
    );
}

/// 論文ツリーの 1 行の状態。
struct RowState {
    leaf: bool,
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
        ui.label(
            RichText::new("保存した論文")
                .size(crate::theme::caption())
                .color(p.ok),
        );
        ui.horizontal(|ui| {
            let title = ui
                .add(
                    egui::Label::new(
                        RichText::new(&node.title)
                            .size(crate::theme::body())
                            .strong()
                            .color(p.strong),
                    )
                    .sense(egui::Sense::click())
                    .wrap(),
                )
                .mark_button()
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("この論文を開きます");
            if title.clicked() {
                actions.push(Action::Open(node.paper_id.clone()));
            }
            // この作業で読み進めた論文には印（引用から読み進めたなら 📎 も）
            if let Some(via_citation) = visited {
                let (mark, tip) = if via_citation {
                    ("\u{EA88}\u{E39A}", "この作業で、引用から読み進めた論文")
                } else {
                    ("\u{EA88}", "この作業で読み進めた論文")
                };
                ui.label(RichText::new(mark).size(crate::theme::body()))
                    .on_hover_text(tip);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "arXiv:{}　{}",
                    node.paper_id,
                    crate::app::authors_line(&node.authors)
                ))
                .size(crate::theme::caption())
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
            if leaf {
                if l.auto_running.contains(&node.paper_id) {
                    ui.spinner();
                    ui.label(RichText::new("自動サーチ中…（LLM と arXiv の順番待ちを含む）").size(crate::theme::caption()).color(p.weak));
                } else if theme::subtle_button(ui, if has_suggestions { "\u{E30C} 自動サーチし直す" } else { "\u{E30C} 自動サーチ" })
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
                    tree_id: 0,
                }));
            }
            if !l.read_only
                && let Some(tree) = crate::tree_bar::move_menu(ui, &l.trees, l.tree_id)
            {
                actions.push(Action::MoveToTree(node.paper_id.clone(), tree));
            }
            if theme::subtle_button(ui, "外す")
                .on_hover_text("論文グラフから外します（下の論文はひとつ上に付け替えます）")
                .clicked()
            {
                actions.push(Action::Remove(node.paper_id.clone()));
            }
        });
        if let Some(e) = l.auto_errors.get(&node.paper_id) {
            ui.label(
                RichText::new(e)
                    .size(crate::theme::caption())
                    .color(p.error),
            );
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
    if crate::cleanup_view::is_open(crate::cleanup_view::Target::Visited) {
        crate::cleanup_view::page(this, ui, p, &[]);
        return;
    }
    if theme::subtle_button(ui, "整理…")
        .on_hover_text("直近で開いた回数の少ない論文を一覧にして、まとめて外します")
        .clicked()
    {
        crate::cleanup_view::open(&ctx, crate::cleanup_view::Target::Visited);
    }
    let s = this.borrow();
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
    let mut remove = None;
    for paper in papers {
        // PDF はツリーに入れられないので「📄 PDF」で扱う
        let Some(base) = openable_base_id(&paper.id) else {
            continue;
        };
        shown += 1;
        let row = paper_reader_shared::mylib::MyLibraryItem {
            paper_id: base.to_string(),
            title: paper.title.clone(),
            added_at: paper.last_opened_at,
            ..Default::default()
        };
        crate::mylib_view::paper_card(this, ui, p, &row, "開いた日", |ui| {
            crate::mylib_view::mine_button(ui, p, base, &paper.title, &[]);
            if ui
                .button("\u{E4D6} 公開する…")
                .on_hover_text(
                    "「共有された論文」に並べます。全員か、選んだ共有グループだけに公開できます",
                )
                .clicked()
            {
                actions.push(Action::Publish(SharePut {
                    kind: PublishKind::Paper,
                    ref_id: base.to_string(),
                    title: paper.title.clone(),
                    authors: Vec::new(),
                    note: String::new(),
                    listed: true,
                    groups: vec![],
                    days: None,
                    meta_only: false,
                }));
                ui.close();
            }
            if tree_ids.contains(base) {
                ui.label(
                    RichText::new("論文グラフにあります")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            } else if let Some(parent) =
                add_menu(ui, "論文グラフに追加 ▸", &l.nodes, &HashSet::new())
            {
                actions.push(Action::AddToTree(LibraryPut {
                    paper_id: base.to_string(),
                    parent_id: parent,
                    title: paper.title.clone(),
                    authors: Vec::new(),
                    summary: String::new(),
                    tree_id: 0,
                }));
            }
            ui.separator();
            for (label, hint, purge) in [
                (
                    "見た論文から外す",
                    "一覧から外します。保存した本文と図は残ります",
                    false,
                ),
                (
                    "外して、保存した本文と図も消す",
                    "次に開くときは、サイトから取り直します（図と本文は全員で共有しています）",
                    true,
                ),
            ] {
                let offer = paper.cached || !purge;
                if offer && ui.button(label).on_hover_text(hint).clicked() {
                    remove = Some((paper.id.clone(), purge));
                    ui.close();
                }
            }
        });
        ui.add_space(6.0);
    }
    if shown == 0 {
        ui.label(
            RichText::new("まだ論文を開いていません（PDF は「\u{E23A} PDF」にあります）。")
                .color(p.text),
        );
    }
    if let PapersStatus::Loaded(r) = &s.papers {
        let c = &r.cache;
        ui.label(
            RichText::new(format!(
                "この Mac に保存: 本文 {} 本（{}）・図 {} 枚（{}）",
                c.papers,
                crate::app::format_bytes(c.html_bytes),
                c.assets,
                crate::app::format_bytes(c.asset_bytes)
            ))
            .size(crate::theme::caption())
            .color(p.weak),
        );
    }
    drop(s);
    if let Some((id, purge)) = remove {
        state::delete_recent_paper(this, &ctx, id, purge);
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
