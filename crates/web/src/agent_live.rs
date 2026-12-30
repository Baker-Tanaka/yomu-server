//! 隅の知らせ: AI が手を動かしているあいだと、下書きの確認を待っているあいだだけ、ほかの画面に小さく出す。
//! 詳しくは Sheaf の画面の作業台（stage_view.rs）で見る。
//!
//! - 下のボタンに重なることがあるので、✕ で消せる。下書きの知らせは、しばらくしたら自分で消える
//!   （待っていることは、Sheaf の一覧でも分かる）

use std::cell::{Cell, RefCell};

use eframe::egui;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::HtmlElement;

use crate::state::SharedRef;

const ID: &str = "agent-live";
/// 下書きの知らせを出しておく時間（秒）
const ASK_SECS: f64 = 20.0;

#[derive(Default)]
struct State {
    /// いまの表示（変わったときだけ DOM を触る）
    shown: Option<(String, bool)>,
    /// いま知らせている事（Sheaf の番号・返事を待っているか）と、出し始めた時刻
    about: Option<((i64, bool), f64)>,
    /// 消した知らせ
    dismissed: Option<(i64, bool)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TAPPED: Cell<bool> = const { Cell::new(false) };
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 押せる部品を作る。押したら `flag` を立てる。
fn button(
    ctx: &egui::Context,
    class: &str,
    flag: &'static std::thread::LocalKey<Cell<bool>>,
) -> Option<HtmlElement> {
    let doc = web_sys::window()?.document()?;
    let el: HtmlElement = doc.create_element("button").ok()?.dyn_into().ok()?;
    el.set_class_name(class);
    el.set_attribute("type", "button").ok()?;
    let ctx = ctx.clone();
    let on_click = Closure::<dyn FnMut()>::new(move || {
        flag.set(true);
        ctx.request_repaint();
    });
    el.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .ok()?;
    // ページがあるあいだずっと使う
    on_click.forget();
    Some(el)
}

fn element(ctx: &egui::Context) -> Option<HtmlElement> {
    let doc = web_sys::window()?.document()?;
    if let Some(el) = doc.get_element_by_id(ID) {
        return el.dyn_into().ok();
    }
    let el: HtmlElement = doc.create_element("div").ok()?.dyn_into().ok()?;
    el.set_id(ID);
    let text = button(ctx, "text", &TAPPED)?;
    el.append_child(&text).ok()?;
    let close = button(ctx, "close", &CLOSED)?;
    close.set_text_content(Some("✕"));
    close.set_attribute("aria-label", "この知らせを消す").ok()?;
    el.append_child(&close).ok()?;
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
    if TAPPED.replace(false) {
        crate::library_view::open(this, ctx);
        crate::sheaf_view::open(target);
        crate::library_view::set_view(this, ctx, crate::library_view::LibraryView::Sheaves);
    }
    let about = text.is_some().then_some((target, waiting.is_some()));
    let now = ctx.input(|i| i.time);
    let closed = CLOSED.replace(false);
    let open = with(|s| {
        if s.about.map(|a| a.0) != about {
            s.about = about.map(|a| (a, now));
            s.dismissed = None;
        }
        let since = s.about.map_or(0.0, |a| now - a.1);
        if closed || (waiting.is_some() && since > ASK_SECS) {
            s.dismissed = about;
        } else if waiting.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(ASK_SECS - since + 0.1));
        }
        s.dismissed.is_none()
    });
    // その Sheaf を見ているときは、作業台か下書きの画面に出ているので要らない
    let want = text
        .filter(|_| open && !crate::sheaf_view::is_showing(this, target))
        .map(|t| (t, waiting.is_some()));
    if with(|s| s.shown == want) {
        return;
    }
    let Some(el) = element(ctx) else { return };
    match &want {
        Some((text, asks)) => {
            // AI が名乗った名前や論文の題名が入るので、文字としてだけ入れる
            if let Some(b) = el.first_element_child() {
                b.set_text_content(Some(text));
            }
            let _ = el.set_attribute("data-asks", if *asks { "1" } else { "0" });
            let _ = el.remove_attribute("hidden");
        }
        None => {
            let _ = el.set_attribute("hidden", "");
        }
    }
    with(|s| s.shown = want);
}
