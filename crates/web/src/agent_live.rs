//! 隅の知らせ: AI が動いているあいだと、下書きの確認を待っているあいだだけ、どの画面にも小さく出す。
//! 詳しくは Sheaf の画面の作業台（stage_view.rs）で見る。

use std::cell::{Cell, RefCell};

use eframe::egui;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::HtmlElement;

use crate::state::SharedRef;

const ID: &str = "agent-live";

thread_local! {
    /// いまの表示（変わったときだけ DOM を触る）
    static SHOWN: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
    static TAPPED: Cell<bool> = const { Cell::new(false) };
}

fn element(ctx: &egui::Context) -> Option<HtmlElement> {
    let doc = web_sys::window()?.document()?;
    if let Some(el) = doc.get_element_by_id(ID) {
        return el.dyn_into().ok();
    }
    let el: HtmlElement = doc.create_element("button").ok()?.dyn_into().ok()?;
    el.set_id(ID);
    el.set_attribute("type", "button").ok()?;
    let ctx = ctx.clone();
    let on_click = Closure::<dyn FnMut()>::new(move || {
        TAPPED.set(true);
        ctx.request_repaint();
    });
    el.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .ok()?;
    // ページがあるあいだずっと使う
    on_click.forget();
    doc.body()?.append_child(&el).ok()?;
    Some(el)
}

/// 毎フレーム呼ぶ。
pub fn sync(this: &SharedRef, ctx: &egui::Context) {
    crate::agent_runs::tick(ctx, crate::sheaf_view::waiting_for_ai(this));
    let waiting = crate::webmcp::waiting_for();
    let live = crate::agent_runs::headline();
    let target = waiting.or(live.as_ref().map(|l| l.0)).unwrap_or(0);
    let text = if waiting.is_some() {
        Some("AI の下書きが仕上がりました。確かめてください".to_string())
    } else {
        live.map(|l| l.1).or_else(crate::webmcp::headline)
    };
    // その Sheaf を見ているときは、作業台か下書きの画面に出ているので要らない
    let want = text
        .filter(|_| !crate::sheaf_view::is_showing(this, target))
        .map(|t| (t, waiting.is_some()));
    if TAPPED.replace(false) {
        crate::library_view::open(this, ctx);
        crate::sheaf_view::open(target);
        crate::library_view::set_view(this, ctx, crate::library_view::LibraryView::Sheaves);
    }
    if SHOWN.with(|s| *s.borrow() == want) {
        return;
    }
    let Some(el) = element(ctx) else { return };
    match &want {
        Some((text, asks)) => {
            // AI が名乗った名前や論文の題名が入るので、文字としてだけ入れる
            el.set_text_content(Some(text));
            let _ = el.set_attribute("data-asks", if *asks { "1" } else { "0" });
            let _ = el.remove_attribute("hidden");
        }
        None => {
            let _ = el.set_attribute("hidden", "");
        }
    }
    SHOWN.with(|s| *s.borrow_mut() = want);
}
