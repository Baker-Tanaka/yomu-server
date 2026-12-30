//! コマンドパレットに出す項目と、選ばれた項目の実行。

use eframe::egui;
use paper_reader_shared::{palette_matches, paper_url_from_input};

use crate::command_palette::Item;
use crate::dom::{self, ThemeChoice};
use crate::state::{self, PapersStatus, SharedRef, Tab};
use crate::toc;

/// 見た論文・後で読むから出す件数
const MAX_PAPERS: usize = 8;

/// パレットから実行する操作。
#[derive(Debug, Clone)]
pub enum Command {
    ShowTab(Tab),
    ShowReadLater,
    PlaceBookmark,
    JumpBookmark,
    OpenToc,
    Section(usize),
    /// 配色（画面側の状態も変えるので、次の描画でアプリが適用する）
    Theme(ThemeChoice),
    Feedback,
    OpenLibrary,
    /// 読んでいる論文を中心に引用グラフを開く（ID, 題名）
    OpenGraph(String, String),
    OpenUrl(String),
    Search(String),
}

fn item(group: &'static str, label: impl Into<String>, action: Command) -> Item<Command> {
    Item {
        group,
        label: label.into(),
        action,
    }
}

/// `query` に合う項目。入力が arXiv の URL・ID なら開く項目を先頭に、検索の項目を最後に出す。
pub fn items(shared: &SharedRef, query: &str) -> Vec<Item<Command>> {
    let s = shared.borrow();
    let mut all = Vec::new();
    if s.paper_ref().is_some() {
        all.push(item("本文", "目次を開く", Command::OpenToc));
        all.push(item(
            "付箋",
            "付箋を貼る（ここまで読んだ）",
            Command::PlaceBookmark,
        ));
        if s.bookmark.is_some() {
            all.push(item("付箋", "付箋へ移動", Command::JumpBookmark));
        }
    }
    if let Some((id, title)) = s.paper_ref()
        && paper_reader_shared::library::arxiv_base_id(&id).is_some()
    {
        all.push(item(
            "本文",
            "この論文を論文グラフで開く（引用を広げる）",
            Command::OpenGraph(id, title),
        ));
    }
    for (tab, label) in [
        (Tab::Explain, "解説を表示"),
        (Tab::Paper, "この論文の要点・対訳・質問を表示"),
        (Tab::History, "履歴を表示"),
        (Tab::Grammar, "文法項目を表示"),
        (Tab::Words, "単語帳を表示"),
    ] {
        // 英語の機能がオフなら、英語のタブ（文法項目・単語帳）は出さない
        if tab.needs_english() && !s.features.english {
            continue;
        }
        all.push(item("移動", label, Command::ShowTab(tab)));
    }
    all.push(item("移動", "後で読むを表示", Command::ShowReadLater));
    all.push(item(
        "移動",
        "論文ライブラリを開く（探す・後で読む・PDF・共有・Sheaf）",
        Command::OpenLibrary,
    ));
    for (choice, label) in [
        (ThemeChoice::Light, "配色をライトにする"),
        (ThemeChoice::Dark, "配色をダークにする"),
        (ThemeChoice::System, "配色を自動（OS の設定）にする"),
    ] {
        all.push(item("設定", label, Command::Theme(choice)));
    }
    // 不具合・要望はサーバーで無効にできる（FEEDBACK_ENABLED）
    if matches!(&s.health, crate::state::HealthStatus::Ok(h) if h.feedback) {
        all.push(item("設定", "不具合・要望を書く", Command::Feedback));
    }

    // 節と論文は数が多いので、何も打っていないときは出さない
    if !query.is_empty() {
        for (i, section) in toc::sections().into_iter().enumerate() {
            all.push(item("節へ移る", section.title, Command::Section(i)));
        }
        let open = |id: &str| Command::OpenUrl(paper_reader_shared::paper_open_url(id));
        for paper in s.read_later.items.iter().take(MAX_PAPERS) {
            all.push(item("後で読む", paper.title.clone(), open(&paper.id)));
        }
        if let PapersStatus::Loaded(r) = &s.papers {
            for paper in r.papers.iter().take(MAX_PAPERS) {
                all.push(item("見た論文", paper.title.clone(), open(&paper.id)));
            }
        }
    }
    all.retain(|i| palette_matches(query, &format!("{} {}", i.group, i.label)));

    if !query.is_empty() {
        if let Some(url) = paper_url_from_input(query) {
            all.insert(
                0,
                item(
                    "論文",
                    format!("この論文を開く: {query}"),
                    Command::OpenUrl(url),
                ),
            );
        }
        all.push(item(
            "検索",
            format!("「{query}」を論文ライブラリで探す"),
            Command::Search(query.to_string()),
        ));
    }
    all
}

pub fn run(shared: &SharedRef, ctx: &egui::Context, command: Command) {
    // 解説ペインの内容を出す操作は、スマホではシートを上げる
    let reveal = || dom::raise_sheet(dom::Sheet::Half);
    match command {
        Command::ShowTab(tab) => {
            // タブは読む画面にあるので、論文ライブラリの上からでも見えるようにする
            if shared.borrow().library.open {
                crate::library_view::close(shared, ctx);
            }
            state::show_tab(shared, tab);
            reveal();
        }
        Command::ShowReadLater => {
            // 後で読むは論文ライブラリの「マイ論文」にある
            crate::library_view::open(shared, ctx);
            crate::library_view::set_view(shared, ctx, crate::library_view::LibraryView::Later);
        }
        Command::PlaceBookmark => state::place_bookmark(shared, ctx),
        Command::JumpBookmark => state::jump_to_bookmark(shared),
        Command::OpenToc => toc::open(),
        Command::Section(index) => toc::jump(index),
        Command::Theme(choice) => shared.borrow_mut().requested_theme = Some(choice),
        Command::Feedback => state::request_feedback(shared, ctx),
        Command::OpenLibrary => crate::library_view::open(shared, ctx),
        Command::OpenGraph(id, title) => crate::library_view::open_graph(shared, ctx, &id, &title),
        Command::OpenUrl(url) => state::open_paper(shared, ctx, url),
        Command::Search(query) => state::search(shared, ctx, &query),
    }
    ctx.request_repaint();
}
