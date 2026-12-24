//! 付箋の処理。

use eframe::egui;
use paper_reader_shared::request::Ticket;

use super::{Shared, SharedRef, toast};
use crate::dom;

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

/// 開いた PDF の付箋を印にし、`jump` ならその位置へ移る。ページが無ければ（別の版など）知らせる。
pub(super) fn apply_pdf_bookmark(
    s: &mut Shared,
    bookmark: Option<paper_reader_shared::Bookmark>,
    jump: bool,
) {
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
