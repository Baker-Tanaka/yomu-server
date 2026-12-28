//! 本文に重ねる対訳: オンの間、論文（HTML）の段落にカーソルを合わせる（スマホはタップ）と、訳を吹き出しで出す。
//!
//! - 訳すのは指した段落だけ（LLM は 1 件ずつ）。訳した分はサーバーに残るので、次はすぐ出る
//! - 本文の取り込み（段落の番号を付けて渡す）は、オンにして最初に段落を指したときに行う
//! - 訳は LLM が書いた文字なので、textContent に入れる。数式は本文の <math> を写す

use std::cell::{Cell, RefCell};

use paper_reader_shared::passage::{TranslateRequest, TranslatedPassage, math_segments};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Document, Element, Event, HtmlElement};

use crate::state::SharedRef;

const STORE_KEY: &str = "paper-reader.hover-translate";
const POPUP_ID: &str = "hover-translate";
/// カーソルが通り過ぎただけの段落は訳さない
const SHOW_DELAY_MS: i32 = 250;
/// 吹き出しへカーソルを移すあいだは消さない
const HIDE_DELAY_MS: i32 = 350;
const MAX_WIDTH: f64 = 640.0;

#[derive(Default)]
struct State {
    /// いま訳を出せる論文（HTML を読んでいるときだけ）
    key: Option<String>,
    this: Option<SharedRef>,
    /// 取り込んだ段落と訳（まだ取り込んでいなければ None）
    items: Option<Vec<TranslatedPassage>>,
    loading: bool,
    translating: bool,
    error: Option<String>,
    /// 吹き出しを出している段落
    at: Option<(u32, Element)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static ON: Cell<Option<bool>> = const { Cell::new(None) };
    static LISTENING: Cell<bool> = const { Cell::new(false) };
    /// 遅らせた操作の世代（新しい操作が来たら、前のものは何もしない）
    static SEQ: Cell<u64> = const { Cell::new(0) };
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

pub fn is_on() -> bool {
    ON.with(|on| {
        on.get().unwrap_or_else(|| {
            let saved = storage()
                .and_then(|s| s.get_item(STORE_KEY).ok().flatten())
                .is_some_and(|v| v == "1");
            on.set(Some(saved));
            saved
        })
    })
}

pub fn toggle() {
    let next = !is_on();
    ON.with(|on| on.set(Some(next)));
    if let Some(s) = storage() {
        let _ = s.set_item(STORE_KEY, if next { "1" } else { "0" });
    }
    if !next {
        hide();
    }
}

/// 毎フレーム呼ぶ: 読んでいる論文が変わったら、前の論文の訳を捨てる。
pub fn tick(this: &SharedRef) {
    let key = {
        let s = this.borrow();
        let html = !s.library.open
            && s.paper_ref()
                .is_some_and(|(id, _)| paper_reader_shared::pdf::pdf_id_of(&id).is_none());
        html.then(|| s.item_key()).flatten()
    };
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.key == key {
            return false;
        }
        *s = State {
            key,
            this: Some(this.clone()),
            ..Default::default()
        };
        true
    });
    if changed {
        render();
    }
    if !LISTENING.with(|l| l.replace(true)) {
        listen();
    }
}

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

fn listen() {
    let Some(doc) = document() else { return };
    let over = Closure::<dyn FnMut(Event)>::new(|ev: Event| {
        if !is_on() {
            return;
        }
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return;
        };
        if target
            .closest(&format!("#{POPUP_ID}"))
            .ok()
            .flatten()
            .is_some()
        {
            later(HIDE_DELAY_MS, || {});
            return;
        }
        match crate::dom::block_at(&target) {
            Some((loc, el)) => {
                let same = STATE.with(|s| s.borrow().at.as_ref().is_some_and(|a| a.0 == loc));
                if same {
                    later(HIDE_DELAY_MS, || {});
                } else {
                    later(SHOW_DELAY_MS, move || show(loc, el));
                }
            }
            None => later(HIDE_DELAY_MS, hide),
        }
    });
    let _ = doc.add_event_listener_with_callback("mouseover", over.as_ref().unchecked_ref());
    over.forget();
    // 本文を送ると位置がずれるので消す（吹き出しの中を送ったときは残す）
    let scroll = Closure::<dyn FnMut(Event)>::new(|ev: Event| {
        let inside = ev
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .is_some_and(|t| t.id() == POPUP_ID);
        if !inside && STATE.with(|s| s.borrow().at.is_some()) {
            later(0, hide);
        }
    });
    let _ = doc.add_event_listener_with_callback_and_bool(
        "scroll",
        scroll.as_ref().unchecked_ref(),
        true,
    );
    scroll.forget();
}

/// 前に遅らせた操作をやめて、`ms` 後に `run` する。
fn later(ms: i32, run: impl FnOnce() + 'static) {
    let seq = SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let f = Closure::once_into_js(move || {
        if SEQ.with(Cell::get) == seq {
            run();
        }
    });
    if let Some(w) = web_sys::window() {
        let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(f.unchecked_ref(), ms);
    }
}

fn hide() {
    STATE.with(|s| s.borrow_mut().at = None);
    render();
}

fn show(loc: u32, el: Element) {
    // 文を選んでいる間は出さない（選択の操作のじゃまをしない）
    let selecting = web_sys::window()
        .and_then(|w| w.get_selection().ok().flatten())
        .is_some_and(|s| !s.is_collapsed());
    let ready = STATE.with(|s| s.borrow().key.is_some());
    if selecting || !ready {
        hide();
        return;
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.at = Some((loc, el));
        s.error = None;
    });
    render();
    load_then_translate();
}

fn load_then_translate() {
    let start = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.items.is_some() {
            return None;
        }
        if s.loading {
            return Some(None);
        }
        let (key, this) = (s.key.clone()?, s.this.clone()?);
        s.loading = true;
        Some(Some((key, this)))
    });
    match start {
        None => translate_shown(),
        Some(None) => {}
        Some(Some((key, this))) => {
            render();
            wasm_bindgen_futures::spawn_local(async move {
                let title = crate::doc_text::current(&this)
                    .map(|c| c.1)
                    .unwrap_or_default();
                let r = match crate::doc_text::index(&this, &key, &title).await {
                    Ok(_) => crate::api::fetch_translation(&key).await,
                    Err(e) => Err(e),
                };
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if s.key.as_ref() != Some(&key) {
                        return;
                    }
                    s.loading = false;
                    match r {
                        Ok(r) => s.items = Some(r.items),
                        Err(e) => s.error = Some(e),
                    }
                });
                render();
                translate_shown();
            });
        }
    }
}

/// 指している段落の、まだ訳していない分を 1 つずつ訳す。指す先が変われば、次はそちら。
fn translate_shown() {
    let next = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.translating || s.error.is_some() {
            return None;
        }
        let loc = s.at.as_ref()?.0;
        let seq = s
            .items
            .as_ref()?
            .iter()
            .find(|x| x.loc == loc && x.translation.is_empty())?
            .seq;
        let key = s.key.clone()?;
        s.translating = true;
        Some((key, seq))
    });
    let Some((key, seq)) = next else { return };
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::translate_passage(&TranslateRequest {
            key: key.clone(),
            seq,
        })
        .await;
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.key.as_ref() != Some(&key) {
                return;
            }
            s.translating = false;
            match r {
                Ok(t) => {
                    if let Some(x) = s
                        .items
                        .as_mut()
                        .and_then(|v| v.iter_mut().find(|x| x.seq == seq))
                    {
                        *x = t;
                    }
                }
                Err(e) => s.error = Some(e),
            }
        });
        render();
        translate_shown();
    });
}

fn popup() -> Option<HtmlElement> {
    let doc = document()?;
    if let Some(el) = doc.get_element_by_id(POPUP_ID) {
        return el.dyn_into().ok();
    }
    let el: HtmlElement = doc.create_element("div").ok()?.dyn_into().ok()?;
    el.set_id(POPUP_ID);
    let _ = el.set_attribute("role", "tooltip");
    let _ = el.set_attribute("lang", "ja");
    el.set_hidden(true);
    doc.body()?.append_child(&el).ok()?;
    Some(el)
}

fn render() {
    let (Some(doc), Some(popup)) = (document(), popup()) else {
        return;
    };
    STATE.with(|s| {
        let s = s.borrow();
        let Some((loc, block)) = s.at.as_ref().filter(|_| is_on()) else {
            popup.set_hidden(true);
            return;
        };
        popup.set_text_content(None);
        let line = |class: &str| {
            let p = doc.create_element("p").ok()?;
            p.set_class_name(class);
            popup.append_child(&p).ok()?;
            Some(p)
        };
        let note = |text: &str, class: &str| {
            if let Some(p) = line(class) {
                p.set_text_content(Some(text));
            }
        };
        if let Some(e) = &s.error {
            note(e, "ht-error");
        } else if let Some(items) = &s.items {
            let mine: Vec<&TranslatedPassage> = items.iter().filter(|x| x.loc == *loc).collect();
            if mine.is_empty() {
                note("この段落は対訳の対象ではありません", "ht-note");
            }
            for x in mine {
                if x.translation.is_empty() {
                    note("訳しています…", "ht-note");
                    break;
                }
                if let Some(p) = line("ht-text") {
                    fill(&doc, &p, block, &x.translation);
                }
            }
        } else {
            note("本文を取り込んでいます…", "ht-note");
        }
        popup.set_hidden(false);
        place(&popup, block);
    });
}

/// 訳を入れる。数式は、本文の同じ式の <math> を写す（無ければ書いたまま）。
fn fill(doc: &Document, into: &Element, block: &Element, translation: &str) {
    for (math, part) in math_segments(translation) {
        let copy = math
            .then(|| crate::formula::find_math(block, &part))
            .flatten()
            .and_then(|m| m.clone_node_with_deep(true).ok());
        let node = match copy {
            Some(n) => n,
            None if math => doc.create_text_node(&format!("${part}$")).into(),
            None => doc.create_text_node(&part).into(),
        };
        let _ = into.append_child(&node);
    }
}

/// 段落の下（入らなければ上、どちらも無理なら画面の下）に置く。
fn place(popup: &HtmlElement, block: &Element) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let size = |v: Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>| {
        v.ok().and_then(|v| v.as_f64()).unwrap_or(800.0)
    };
    let (vw, vh) = (size(window.inner_width()), size(window.inner_height()));
    let r = block.get_bounding_client_rect();
    let width = r.width().clamp(260.0, MAX_WIDTH).min(vw - 16.0);
    let left = r.left().clamp(8.0, (vw - width - 8.0).max(8.0));
    let style = popup.style();
    let _ = style.set_property("width", &format!("{width}px"));
    let _ = style.set_property("left", &format!("{left}px"));
    let height = f64::from(popup.offset_height());
    let top = if r.bottom() + 6.0 + height <= vh - 8.0 {
        r.bottom() + 6.0
    } else if r.top() - 6.0 - height >= 8.0 {
        r.top() - 6.0 - height
    } else {
        (vh - height - 8.0).max(8.0)
    };
    let _ = style.set_property("top", &format!("{top}px"));
}
