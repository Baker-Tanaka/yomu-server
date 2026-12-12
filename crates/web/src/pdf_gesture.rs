//! PDF の拡大・縮小の操作（マウス・トラックパッド・指・キーボード）。拡大率の計算は shared の zoom.rs。
//!
//! - Ctrl（Mac は ⌘ も）＋ホイール: ポインタの位置を中心に拡大・縮小する。トラックパッドのピンチも
//!   ブラウザは Ctrl 付きのホイールとして送るので、同じ道で滑らかに効く。Ctrl なしのホイールはふつうのスクロール
//! - 2 本指のピンチ（スマホ・タブレット）: 指を動かしている間は CSS の transform で引き伸ばして見せ、
//!   離したら指の中心を保って新しい拡大率で描き直す。ブラウザ自体の拡大（絵が粗くなる）はさせない
//! - Ctrl（⌘）＋「＋」「−」「0」: PDF を表示していて、入力欄や解説ペイン（egui）に入力していないときだけ
//!
//! リスナーは PDF の入れ物（.pdf-doc）に付け、関数は Viewer が持つ（閉じたら一緒に外れる）。
//! キーボードだけは document に 1 度だけ付ける。

use std::cell::{Cell, RefCell};

use paper_reader_shared::zoom::{pinch_zoom, wheel_zoom};
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::{
    AddEventListenerOptions, Element, HtmlElement, KeyboardEvent, TouchEvent, TouchList, WheelEvent,
};

/// 2 本指のピンチの途中の状態
struct Pinch {
    seq: u32,
    start_distance: f64,
    start_zoom: f64,
    /// 指を置いたときの 2 本の中心（画面の座標）
    center: (f64, f64),
    zoom: f64,
}

thread_local! {
    static PINCH: RefCell<Option<Pinch>> = const { RefCell::new(None) };
    static KEYS_INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// PDF の入れ物に操作を付ける。関数は `callbacks`（Viewer が持つ）に入れる。
pub fn install(
    root: &HtmlElement,
    seq: u32,
    callbacks: &mut Vec<Closure<dyn FnMut(JsValue)>>,
) -> Result<(), String> {
    let wheel = Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
        if let Ok(ev) = ev.dyn_into::<WheelEvent>() {
            on_wheel(seq, &ev);
        }
    });
    let start = touch_handler(seq, on_touch_start);
    let moved = {
        let root = root.clone();
        Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
            if let Ok(ev) = ev.dyn_into::<TouchEvent>() {
                on_touch_move(&root, &ev);
            }
        })
    };
    let end = {
        let root = root.clone();
        Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
            if let Ok(ev) = ev.dyn_into::<TouchEvent>() {
                on_touch_end(&root, &ev);
            }
        })
    };
    // Safari の独自のピンチ（gesture*）は止める（拡大はアプリで行う）
    let gesture = Closure::<dyn FnMut(JsValue)>::new(|ev: JsValue| {
        if let Ok(ev) = ev.dyn_into::<web_sys::Event>() {
            ev.prevent_default();
        }
    });
    for (kind, f) in [
        ("wheel", &wheel),
        ("touchstart", &start),
        ("touchmove", &moved),
        ("touchend", &end),
        ("touchcancel", &end),
        ("gesturestart", &gesture),
        ("gesturechange", &gesture),
    ] {
        listen(root, kind, f)?;
    }
    callbacks.extend([wheel, start, moved, end, gesture]);
    install_keys()
}

/// preventDefault するので passive にしない。
fn listen(target: &Element, kind: &str, f: &Closure<dyn FnMut(JsValue)>) -> Result<(), String> {
    let options = AddEventListenerOptions::new();
    options.set_passive(false);
    target
        .add_event_listener_with_callback_and_add_event_listener_options(
            kind,
            f.as_ref().unchecked_ref(),
            &options,
        )
        .map_err(|_| format!("{kind} を購読できません"))
}

fn touch_handler(seq: u32, f: fn(u32, &TouchEvent)) -> Closure<dyn FnMut(JsValue)> {
    Closure::new(move |ev: JsValue| {
        if let Ok(ev) = ev.dyn_into::<TouchEvent>() {
            f(seq, &ev);
        }
    })
}

// ───────────── ホイール ─────────────

fn on_wheel(seq: u32, ev: &WheelEvent) {
    if !(ev.ctrl_key() || ev.meta_key()) {
        return;
    }
    // ブラウザのページ全体の拡大をさせない
    ev.prevent_default();
    let Some(zoom) = crate::pdf_view::zoom_of(seq) else {
        return;
    };
    let next = wheel_zoom(zoom, ev.delta_y(), ev.delta_mode());
    let anchor = (f64::from(ev.client_x()), f64::from(ev.client_y()));
    crate::pdf_view::zoom_to(seq, next, Some(anchor));
}

// ───────────── 2 本指のピンチ ─────────────

/// 2 本の指の (距離, 中心)。
fn two_fingers(touches: &TouchList) -> Option<(f64, (f64, f64))> {
    if touches.length() != 2 {
        return None;
    }
    let a = touches.get(0)?;
    let b = touches.get(1)?;
    let (ax, ay) = (f64::from(a.client_x()), f64::from(a.client_y()));
    let (bx, by) = (f64::from(b.client_x()), f64::from(b.client_y()));
    Some(((ax - bx).hypot(ay - by), ((ax + bx) / 2.0, (ay + by) / 2.0)))
}

fn on_touch_start(seq: u32, ev: &TouchEvent) {
    let Some((distance, center)) = two_fingers(&ev.touches()) else {
        return;
    };
    let Some(zoom) = crate::pdf_view::zoom_of(seq) else {
        return;
    };
    if ev.cancelable() {
        ev.prevent_default();
    }
    PINCH.with(|p| {
        *p.borrow_mut() = Some(Pinch {
            seq,
            start_distance: distance,
            start_zoom: zoom,
            center,
            zoom,
        });
    });
}

fn on_touch_move(root: &HtmlElement, ev: &TouchEvent) {
    let Some((distance, _)) = two_fingers(&ev.touches()) else {
        return;
    };
    let preview = PINCH.with(|p| {
        let mut p = p.borrow_mut();
        let pinch = p.as_mut()?;
        pinch.zoom = pinch_zoom(pinch.start_zoom, pinch.start_distance, distance);
        Some((pinch.zoom / pinch.start_zoom, pinch.center))
    });
    let Some((scale, (cx, cy))) = preview else {
        return;
    };
    if ev.cancelable() {
        ev.prevent_default();
    }
    // 描き直さずに引き伸ばして見せる（指の中心を起点に）。origin は変形していない入れ物の座標
    let style = root.style();
    if style
        .get_property_value("transform")
        .unwrap_or_default()
        .is_empty()
    {
        let r = root.get_bounding_client_rect();
        let _ = style.set_property(
            "transform-origin",
            &format!("{}px {}px", cx - r.left(), cy - r.top()),
        );
    }
    let _ = style.set_property("transform", &format!("scale({scale})"));
}

fn on_touch_end(root: &HtmlElement, ev: &TouchEvent) {
    // 2 本のうち 1 本でも離したら終わり
    if ev.touches().length() >= 2 {
        return;
    }
    let Some(pinch) = PINCH.with(|p| p.borrow_mut().take()) else {
        return;
    };
    let style = root.style();
    let _ = style.remove_property("transform");
    let _ = style.remove_property("transform-origin");
    if (pinch.zoom - pinch.start_zoom).abs() > 1e-6 {
        crate::pdf_view::zoom_to(pinch.seq, pinch.zoom, Some(pinch.center));
    }
}

// ───────────── キーボード ─────────────

fn install_keys() -> Result<(), String> {
    if KEYS_INSTALLED.get() {
        return Ok(());
    }
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("document がありません")?;
    let on_key = Closure::<dyn FnMut(KeyboardEvent)>::new(|ev: KeyboardEvent| on_key(&ev));
    doc.add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref())
        .map_err(|_| "keydown を購読できません")?;
    // ページがあるあいだずっと使う
    on_key.forget();
    KEYS_INSTALLED.set(true);
    Ok(())
}

/// Ctrl（⌘）＋キーの拡大・縮小の向き。対象のキーでなければ None。
fn key_dir(key: &str) -> Option<i32> {
    match key {
        "+" | "=" | ";" => Some(1),
        "-" | "_" => Some(-1),
        "0" => Some(0),
        _ => None,
    }
}

fn on_key(ev: &KeyboardEvent) {
    if !(ev.ctrl_key() || ev.meta_key()) || ev.alt_key() {
        return;
    }
    let Some(dir) = key_dir(&ev.key()) else {
        return;
    };
    // 入力欄・解説ペイン（egui の canvas）にいるときは、そちらに任せる
    let focus = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element());
    let in_paper_or_body = focus.as_ref().is_none_or(|el| {
        el.tag_name().eq_ignore_ascii_case("body")
            || el.closest("#paper").ok().flatten().is_some()
                && !matches!(
                    el.tag_name().to_ascii_lowercase().as_str(),
                    "input" | "textarea" | "select"
                )
    });
    if in_paper_or_body && crate::pdf_view::zoom_step(dir) {
        ev.prevent_default();
    }
}
