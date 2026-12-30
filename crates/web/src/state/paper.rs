//! 論文・PDF を開く処理と、読み進めた道すじ。

use eframe::egui;
use paper_reader_shared::paper_url_from_input;
use paper_reader_shared::request::Ticket;

use super::bookmark::apply_pdf_bookmark;
use super::{DictStatus, Shared, SharedRef, Tab, toast};
use crate::dom;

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

/// 入力欄の内容が論文の URL / arXiv ID なら開き、それ以外なら検索する。
pub fn submit_input(this: &SharedRef, ctx: &egui::Context, input: &str) {
    let input = input.trim();
    if input.is_empty() {
        return;
    }
    // DOI は論文ライブラリの検索で引く（開ける版・無料の版・出版社のページを見せる）
    if paper_reader_shared::biblio::clean_doi(input).is_some() {
        crate::library_view::search_direct(this, ctx, input);
        return;
    }
    match paper_url_from_input(input) {
        Some(url) => open_paper(this, ctx, url),
        None => search(this, ctx, input),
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
    // マイライブラリ・論文グラフの PDF（共有キー）
    if let Some(key) = id.strip_prefix("pdf:") {
        super::open_shared_pdf(
            this,
            ctx,
            paper_reader_shared::share::PdfShareTarget {
                key: key.to_string(),
                page: None,
                quote: String::new(),
            },
        );
        return;
    }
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

/// アップロードした PDF を左ペインに表示する（pdf_app.rs。描画は Rust の hayro）。
pub fn open_pdf(this: &SharedRef, ctx: &egui::Context, item: paper_reader_shared::pdf::PdfItem) {
    let opening = begin_open(this, false);
    open_pdf_at(this, ctx, opening, item, None, None, String::new());
}

/// 論文・PDF を開く 1 回の要求。
#[derive(Debug, Clone, Copy)]
pub(super) struct Opening {
    ticket: Ticket,
    /// 引用（参考文献のカード）から開いた
    via_citation: bool,
}

impl Opening {
    /// 後からほかの論文・PDF を開いていないか。応答は、これを確かめてから反映する。
    pub(super) fn is_current(self, s: &Shared) -> bool {
        s.open_seq.is_latest(self.ticket)
    }
}

/// 論文・PDF を開き始める（読む画面に戻り、「読み込み中」にする）。前の要求の応答は以後反映しない。
pub(super) fn begin_open(this: &SharedRef, via_citation: bool) -> Opening {
    leave_library(this);
    let mut s = this.borrow_mut();
    // 開けなかったときに戻す（続けて開いたときは、はじめに読んでいたものを残す）
    if matches!(s.paper, PaperStatus::Loaded { .. }) {
        s.paper_before = Some(s.paper.clone());
    }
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
pub(super) fn fail_open(s: &mut Shared, error: String) {
    s.trail.cancel_pending();
    // 本文がまだ左に残っていれば、読んでいた論文に戻して、理由だけを知らせる
    if let Some(before) = s.paper_before.take() {
        s.paper = before;
        s.toast = Some(super::Toast {
            text: format!("開けませんでした: {error}"),
            error: true,
            until: None,
        });
        return;
    }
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
pub(super) fn open_pdf_at(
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
        crate::jump_back::forget();
        this.borrow_mut().paper_before = None;
        let is_current = || opening.is_current(&this.borrow());
        let result = crate::pdf_app::open(&item.file_url(), &item.share_key, is_current).await;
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
                crate::jump_back::forget();
                s.paper_before = None;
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
