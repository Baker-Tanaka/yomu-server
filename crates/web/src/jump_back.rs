//! 本文の別の場所（目次の節・根拠・文献の一覧）へ跳んだあと、元の位置へ戻るボタン。
//!
//! 跳ぶ前の位置を 1 つだけ覚える。戻るか、しばらくたつか、別の論文を開いたら消える。

use std::cell::RefCell;

use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Element, HtmlElement};

const ID: &str = "app-jump-back";
/// 押さなければ消えるまで（ミリ秒）
const LIFE_MS: i32 = 40_000;

#[derive(Default)]
struct State {
    from: Option<i32>,
    /// 覚えるたびに増える番号（前の時計で、新しいボタンを消さない）
    turn: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn by_id(id: &str) -> Option<Element> {
    web_sys::window()?.document()?.get_element_by_id(id)
}

fn button() -> Option<HtmlElement> {
    if let Some(el) = by_id(ID) {
        return el.dyn_into().ok();
    }
    let doc = web_sys::window()?.document()?;
    let el: HtmlElement = doc.create_element("button").ok()?.dyn_into().ok()?;
    el.set_id(ID);
    el.set_attribute("type", "button").ok()?;
    el.set_text_content(Some("← 元の位置へ戻る"));
    let on_click = Closure::<dyn FnMut()>::new(|| {
        let from = STATE.with(|s| s.borrow_mut().from.take());
        if let (Some(y), Some(paper)) = (from, by_id("paper")) {
            paper.set_scroll_top(y);
        }
        forget();
    });
    el.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .ok()?;
    // ページがあるあいだずっと使う
    on_click.forget();
    by_id("paper-column")?.append_child(&el).ok()?;
    Some(el)
}

/// 跳ぶ直前に呼ぶ。続けて跳んだときは、はじめの位置を残す。
pub fn remember() {
    let Some(paper) = by_id("paper") else { return };
    let y = paper.scroll_top();
    let turn = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.from.get_or_insert(y);
        s.turn += 1;
        s.turn
    });
    if let Some(el) = button() {
        el.set_hidden(false);
    }
    wasm_bindgen_futures::spawn_local(async move {
        crate::doc_text::sleep(LIFE_MS).await;
        if STATE.with(|s| s.borrow().turn == turn) {
            forget();
        }
    });
}

/// 覚えた位置を捨てる（別の論文を開いたとき）。
pub fn forget() {
    STATE.with(|s| s.borrow_mut().from = None);
    if let Some(el) = by_id(ID).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        el.set_hidden(true);
    }
}
