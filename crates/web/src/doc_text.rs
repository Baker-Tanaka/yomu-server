//! 表示中の論文・PDF の本文を、場所つきの文章として取り出してサーバーに渡す（要点・対訳・質問・請求項の土台）。
//! HTML は段落の番号（付箋と同じ）、PDF はページの番号を付ける。

use eframe::egui;
use paper_reader_shared::passage::{IndexState, Passage, PassagesPut};
use paper_reader_shared::pdf::pdf_id_of;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::state::SharedRef;

/// 文字を取り出す PDF のページの上限
const MAX_PDF_PAGES: u32 = 400;
/// PDF の文字がそろうのを待つ間隔と上限（ミリ秒）
const POLL_MS: i32 = 120;
const MAX_WAIT_MS: i32 = 90_000;

/// `ms` ミリ秒待つ。
pub async fn sleep(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let done = Closure::once_into_js(move || {
            let _ = resolve.call0(&JsValue::NULL);
        });
        if let Some(w) = web_sys::window() {
            let _ =
                w.set_timeout_with_callback_and_timeout_and_arguments_0(done.unchecked_ref(), ms);
        }
    });
    let _ = JsFuture::from(promise).await;
}

/// 表示中の文書（鍵・題名）。
pub fn current(this: &SharedRef) -> Option<(String, String)> {
    let s = this.borrow();
    let key = s.item_key()?;
    let (_, title) = s.paper_ref()?;
    Some((key, title))
}

/// 表示中の本文を取り出す。途中でほかの論文を開いたら Err。
pub async fn extract(this: &SharedRef, key: &str) -> Result<Vec<Passage>, String> {
    let is_pdf = this
        .borrow()
        .paper_ref()
        .is_some_and(|(id, _)| pdf_id_of(&id).is_some());
    let moved = || "ほかの論文を開いたので、取り込みをやめました".to_string();
    let still = || current(this).is_some_and(|(k, _)| k == key);
    if !still() {
        return Err(moved());
    }
    if !is_pdf {
        return Ok(crate::dom::passages());
    }
    let mut waited = 0;
    loop {
        match crate::pdf_app::all_text(MAX_PDF_PAGES) {
            None => return Err("PDF を表示していません".into()),
            Some(Ok(pages)) => return Ok(pages),
            Some(Err(_)) if waited >= MAX_WAIT_MS => {
                return Err("PDF の文字を取り出すのに時間がかかりすぎました".into());
            }
            Some(Err(_)) => {}
        }
        sleep(POLL_MS).await;
        waited += POLL_MS;
        if !still() {
            return Err(moved());
        }
    }
}

/// 本文を取り出してサーバーに渡す。
pub async fn index(this: &SharedRef, key: &str, title: &str) -> Result<IndexState, String> {
    let passages = extract(this, key).await?;
    crate::api::put_passages(&PassagesPut {
        key: key.to_string(),
        title: title.to_string(),
        passages,
    })
    .await
}

/// 本文のその場所へ移る。表示中の文書でなければ、開いてから移る。
pub fn jump(this: &SharedRef, ctx: &egui::Context, key: &str, loc: u32) {
    if current(this).is_some_and(|(k, _)| k == key) {
        if !key.starts_with("pdf:") {
            crate::jump_back::remember();
        }
        go(key, loc);
        // スマホでは、移った先が見えるようにシートを下げる
        if crate::dom::is_mobile() {
            crate::dom::set_sheet(crate::dom::Sheet::Peek);
        }
        return;
    }
    crate::library_view::close(this, ctx);
    crate::state::open_by_id(this, ctx, key);
    let (this, ctx, key) = (this.clone(), ctx.clone(), key.to_string());
    wasm_bindgen_futures::spawn_local(async move {
        for _ in 0..(MAX_WAIT_MS / POLL_MS) {
            sleep(POLL_MS).await;
            if current(&this).is_some_and(|(k, _)| k == key) {
                // 開いた直後の付箋への移動のあとに移る
                sleep(400).await;
                if current(&this).is_some_and(|(k, _)| k == key) {
                    go(&key, loc);
                    ctx.request_repaint();
                }
                return;
            }
        }
    });
}

fn go(key: &str, loc: u32) {
    if key.starts_with("pdf:") {
        crate::pdf_app::scroll_to_page(loc);
    } else {
        crate::dom::show_shared_position(&paper_reader_shared::share::SharePosition {
            block: loc,
            hash: String::new(),
            quote: String::new(),
        });
    }
}
