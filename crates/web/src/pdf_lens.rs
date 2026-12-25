//! 段落レンズ: スマホの PDF で、選んだ所の段落だけを画面の下に大きく組み直して見せる（docs/pdf-reading-design.md の 8）。
//!
//! 紙面は動かさない。数式の多い行は組み直すと崩れるので、ページのその部分を描いた絵を入れる。
//! 段落の切り出しは shared の `pdf_paragraph`。表示は DOM（文字の大きさ・折り返し・読み上げをブラウザーに任せる）。

use std::cell::RefCell;

use paper_reader_shared::Mode;
use paper_reader_shared::pdf_paragraph::{Paragraph, Part, continuation, paragraph_at};
use paper_reader_shared::pdf_render::{ImageBox, WorkerRequest, capped_scale};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Document, Element, HtmlCanvasElement};

use crate::dom::SelectionInfo;
use crate::pdf_state::View;

const PANEL_ID: &str = "pdf-lens";
/// 本文の大きさ（CSS px）。数式の絵もこの大きさに合わせる
const TEXT_PX: f32 = 17.0;
/// 数式の絵の周りに足す余白（点）と、描く解像度の上限（点あたりの画素）
const CROP_PAD: f32 = 3.0;
const MAX_CROP_SCALE: f32 = 6.0;

/// 描けるのを待っている数式の絵。
struct Waiting {
    req: u64,
    /// ページの大きさ（点）
    page_w: f32,
    /// 置き場所と、ページの中の範囲
    slots: Vec<(HtmlCanvasElement, ImageBox)>,
    /// 絵 1 点あたりの CSS px
    css: f32,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
    /// 「解説する」で渡す段落
    static TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

/// 選んでいる所の段落を開く。
pub(crate) fn open(view: &mut View) {
    let Some(sel) = view.sel else {
        return;
    };
    let Some((first, next)) = paragraphs(view, sel.page, sel.a.min(sel.b)) else {
        return;
    };
    let mut parts: Vec<(usize, Part)> = first.parts.iter().map(|p| (sel.page, p.clone())).collect();
    let mut text = first.text.clone();
    if let Some(n) = &next {
        join_text(&mut parts, n, sel.page + 1);
        text = join(&text, &n.text);
    }
    TEXT.with(|t| *t.borrow_mut() = text);
    WAITING.with(|w| w.borrow_mut().clear());
    if let Some(panel) = panel() {
        fill(view, &panel, &parts, first.height);
        let _ = panel.remove_attribute("hidden");
        panel.set_scroll_top(0);
        if let Some(close) = panel.query_selector("button").ok().flatten()
            && let Ok(close) = close.dyn_into::<web_sys::HtmlElement>()
        {
            let _ = close.focus();
        }
    }
    view.sel = None;
    view.committed = None;
    view.menu_open = false;
}

/// 段落と、ページをまたぐならその続き。
fn paragraphs(
    view: &mut View,
    page: usize,
    glyph: usize,
) -> Option<(Paragraph, Option<Paragraph>)> {
    let first = paragraph_at(view.glyphs(page)?, glyph)?;
    let next = view
        .glyphs(page)
        .zip(view.glyphs(page + 1))
        .and_then(|(a, b)| continuation(&first, a, b));
    Some((first, next))
}

/// ページをまたぐ文を 1 つにつなぐ。
fn join(a: &str, b: &str) -> String {
    match a.strip_suffix('-') {
        Some(head) => format!("{head}{b}"),
        None => format!("{a} {b}"),
    }
}

fn join_text(parts: &mut Vec<(usize, Part)>, next: &Paragraph, page: usize) {
    let mut rest = next.parts.iter().cloned();
    let mut head = rest.next();
    if let (Some((_, Part::Text(a))), Some(Part::Text(b))) = (parts.last_mut(), &head) {
        *a = join(a, b);
        head = rest.next();
    }
    parts.extend(head.into_iter().chain(rest).map(|p| (page, p)));
}

fn button(doc: &Document, label: &str, class: &str, on_click: fn()) -> Option<Element> {
    let b = doc.create_element("button").ok()?;
    let _ = b.set_attribute("type", "button");
    b.set_class_name(class);
    b.set_text_content(Some(label));
    let f = Closure::<dyn FnMut()>::new(on_click);
    b.add_event_listener_with_callback("click", f.as_ref().unchecked_ref())
        .ok()?;
    // パネルは 1 度だけ作り、ページの寿命まで使う
    f.forget();
    Some(b)
}

/// パネル（無ければ作る）。
fn panel() -> Option<Element> {
    let doc = document()?;
    if let Some(p) = doc.get_element_by_id(PANEL_ID) {
        return Some(p);
    }
    let p = doc.create_element("section").ok()?;
    p.set_id(PANEL_ID);
    let _ = p.set_attribute("aria-label", "段落を大きく表示");
    let bar = doc.create_element("div").ok()?;
    bar.set_class_name("lens-bar");
    bar.append_child(button(&doc, "閉じる", "", close)?.as_ref())
        .ok()?;
    bar.append_child(button(&doc, "解説する", "lens-explain", explain)?.as_ref())
        .ok()?;
    let body = doc.create_element("div").ok()?;
    body.set_class_name("lens-body");
    let note = doc.create_element("p").ok()?;
    note.set_class_name("lens-note");
    note.set_text_content(Some(
        "文字を組み直しています。記号や数式が欠けることがあるので、気になるところは紙面で確かめてください",
    ));
    for e in [&bar, &body, &note] {
        p.append_child(e).ok()?;
    }
    let on_key = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(|e: web_sys::KeyboardEvent| {
        if e.key() == "Escape" {
            e.stop_propagation();
            close();
        }
    });
    p.add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref())
        .ok()?;
    on_key.forget();
    doc.body()?.append_child(&p).ok()?;
    Some(p)
}

fn fill(view: &mut View, panel: &Element, parts: &[(usize, Part)], height: f32) {
    let (Some(doc), Ok(Some(body))) = (document(), panel.query_selector(".lens-body")) else {
        return;
    };
    body.set_text_content(None);
    // 文字の枠の高さは、文字の大きさとほぼ同じ
    let css = TEXT_PX / height.max(1.0);
    let mut slots: Vec<(usize, HtmlCanvasElement, ImageBox)> = Vec::new();
    for (page, part) in parts {
        let (tag, text) = match part {
            Part::Text(t) => ("p", Some(t.as_str())),
            Part::Image(_) => ("canvas", None),
        };
        let Ok(e) = doc.create_element(tag) else {
            continue;
        };
        e.set_text_content(text);
        let _ = body.append_child(&e);
        if let (Part::Image(b), Ok(canvas)) = (part, e.dyn_into::<HtmlCanvasElement>()) {
            let _ = canvas.set_attribute("role", "img");
            let _ = canvas.set_attribute("aria-label", "数式");
            slots.push((*page, canvas, pad(*b)));
        }
    }
    request_crops(view, slots, css);
}

fn pad(b: ImageBox) -> ImageBox {
    ImageBox {
        x0: (b.x0 - CROP_PAD).max(0.0),
        y0: (b.y0 - CROP_PAD).max(0.0),
        x1: b.x1 + CROP_PAD,
        y1: b.y1 + CROP_PAD,
    }
}

/// 数式の絵を、ページごとに 1 回ずつ描いてもらう。
fn request_crops(view: &mut View, slots: Vec<(usize, HtmlCanvasElement, ImageBox)>, css: f32) {
    let dpr = web_sys::window().map_or(1.0, |w| w.device_pixel_ratio()) as f32;
    let mut pages: Vec<usize> = slots.iter().map(|s| s.0).collect();
    pages.dedup();
    for page in pages {
        let size = view.pages[page];
        let req = view.take_req();
        crate::pdf_engine::send(
            &WorkerRequest::Render {
                doc: view.doc,
                page: page as u32 + 1,
                scale: capped_scale(size, (css * dpr).min(MAX_CROP_SCALE)),
                req,
                dark: crate::dom::is_dark(),
            },
            None,
        );
        let slots = slots
            .iter()
            .filter(|s| s.0 == page)
            .map(|(_, c, b)| (c.clone(), *b))
            .collect();
        WAITING.with(|w| {
            w.borrow_mut().push(Waiting {
                req,
                page_w: size.width,
                slots,
                css,
            });
        });
    }
}

/// 頼んだ数式の絵が届いた。このパネルのものでなければ false。
pub(crate) fn on_rendered(req: u64, width: u32, height: u32, pixels: &[u8]) -> bool {
    let waiting = WAITING.with(|w| {
        let mut w = w.borrow_mut();
        let i = w.iter().position(|w| w.req == req)?;
        Some(w.remove(i))
    });
    let Some(w) = waiting else {
        return false;
    };
    let scale = width as f32 / w.page_w.max(1.0);
    for (canvas, b) in &w.slots {
        let drawn = crate::pdf_app::crop_to_canvas(canvas, pixels, (width, height), scale, *b);
        if drawn.is_err() {
            log::warn!("数式の絵を描けません");
        }
        // 段落の文字と同じ大きさで見せ、画面より広ければ CSS が縮める
        let css_w = (b.x1 - b.x0) * w.css;
        let _ = canvas
            .style()
            .set_property("width", &format!("{css_w:.0}px"));
    }
    true
}

pub(crate) fn close() {
    WAITING.with(|w| w.borrow_mut().clear());
    if let Some(p) = document().and_then(|d| d.get_element_by_id(PANEL_ID)) {
        let _ = p.set_attribute("hidden", "");
    }
}

fn explain() {
    let text = TEXT.with(|t| t.borrow().clone());
    close();
    if text.is_empty() {
        return;
    }
    // 解説できる長さに収める（文の途中で切らない）
    let text = paper_reader_shared::pdf_paragraph::clip_sentences(
        &text,
        paper_reader_shared::MAX_TEXT_CHARS,
    );
    crate::pdf_app::explain(SelectionInfo {
        mode: Mode::Sentence,
        context: text.clone(),
        text,
    });
}
