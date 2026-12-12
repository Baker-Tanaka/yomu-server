//! PDF の拡大・縮小の操作（マウス・トラックパッド・指・キーボード）。拡大率の計算は shared の zoom.rs。
//!
//! - Ctrl（Mac は ⌘ も）＋ホイール: ポインタの位置を中心に拡大・縮小する。Chrome・Edge・Firefox はトラックパッドの
//!   ピンチも Ctrl 付きのホイールとして送るので、同じ道で滑らかに効く。Ctrl なしのホイールはふつうのスクロール
//! - Mac の Safari のトラックパッドのピンチは gesture* イベントで届くので、その scale で拡大する
//! - 2 本指のピンチ（スマホ・タブレット）: 指を動かしている間は CSS の transform で引き伸ばして見せ、
//!   離したら指の中心を保って新しい拡大率で描き直す。ブラウザ自体の拡大（絵が粗くなる）はさせない。
//!   3 本目の指が触れたら、その時点の拡大率で終える
//! - Ctrl（⌘）＋「＋」「−」「0」: PDF を表示していて、入力欄や解説ペイン（egui）に入力していないときだけ
//! - ホイールと Safari のピンチは続けて届くので、拡大率は 1 フレームに 1 回だけ反映する（requestAnimationFrame）
//!
//! リスナーは PDF の入れ物（.pdf-doc）に付け、関数は Viewer が持つ（閉じたら一緒に外れる）。
//! キーボードと 1 フレームに 1 回の反映の関数だけは、ページの寿命と同じにする。

use std::cell::{Cell, RefCell};

use js_sys::Reflect;
use paper_reader_shared::zoom::{clamp_zoom, pinch_zoom, wheel_zoom};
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

/// 次のフレームで反映する拡大率
struct Pending {
    seq: u32,
    zoom: f64,
    anchor: (f64, f64),
}

thread_local! {
    static PINCH: RefCell<Option<Pinch>> = const { RefCell::new(None) };
    /// Safari のピンチ（gesture*）の (開いている番号, 始めたときの拡大率)
    static GESTURE: Cell<Option<(u32, f64)>> = const { Cell::new(None) };
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
    static FRAME: RefCell<Option<Closure<dyn FnMut()>>> = const { RefCell::new(None) };
    static FRAME_REQUESTED: Cell<bool> = const { Cell::new(false) };
    static KEYS_INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// PDF を閉じたとき、途中の操作を捨てる（次に開いた PDF に持ち越さない）。
pub fn reset() {
    PINCH.with(|p| p.borrow_mut().take());
    GESTURE.set(None);
    PENDING.with(|p| p.borrow_mut().take());
}

/// PDF の入れ物に操作を付ける。関数は `callbacks`（Viewer が持つ）に入れる。
pub fn install(
    root: &HtmlElement,
    seq: u32,
    callbacks: &mut Vec<Closure<dyn FnMut(JsValue)>>,
) -> Result<(), String> {
    let handler = |f: fn(u32, &HtmlElement, &JsValue)| {
        let root = root.clone();
        Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| f(seq, &root, &ev))
    };
    let wheel = handler(|seq, _, ev| {
        if let Some(ev) = ev.dyn_ref::<WheelEvent>() {
            on_wheel(seq, ev);
        }
    });
    let start = handler(|seq, root, ev| {
        if let Some(ev) = ev.dyn_ref::<TouchEvent>() {
            on_touch_start(seq, root, ev);
        }
    });
    let moved = handler(|seq, root, ev| {
        if let Some(ev) = ev.dyn_ref::<TouchEvent>() {
            on_touch_move(seq, root, ev);
        }
    });
    let end = handler(|_, root, ev| {
        if let Some(ev) = ev.dyn_ref::<TouchEvent>() {
            on_touch_end(root, ev);
        }
    });
    let gesture_start = handler(|seq, _, ev| on_gesture_start(seq, ev));
    let gesture_change = handler(|seq, _, ev| on_gesture_change(seq, ev));
    let gesture_end = handler(|_, _, ev| {
        GESTURE.set(None);
        prevent(ev);
    });
    for (kind, f) in [
        ("wheel", &wheel),
        ("touchstart", &start),
        ("touchmove", &moved),
        ("touchend", &end),
        ("touchcancel", &end),
        ("gesturestart", &gesture_start),
        ("gesturechange", &gesture_change),
        ("gestureend", &gesture_end),
    ] {
        listen(root, kind, f)?;
    }
    callbacks.extend([
        wheel,
        start,
        moved,
        end,
        gesture_start,
        gesture_change,
        gesture_end,
    ]);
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

fn prevent(ev: &JsValue) {
    if let Some(ev) = ev.dyn_ref::<web_sys::Event>()
        && ev.cancelable()
    {
        ev.prevent_default();
    }
}

// ───────────── 1 フレームに 1 回の反映 ─────────────

/// これから反映する拡大率（まだ反映していない分を含む）。
fn target_zoom(seq: u32) -> Option<f64> {
    PENDING
        .with(|p| p.borrow().as_ref().filter(|p| p.seq == seq).map(|p| p.zoom))
        .or_else(|| crate::pdf_view::zoom_of(seq))
}

/// 拡大率を次のフレームで反映する（同じフレームに届いた分はまとめる）。
fn request_zoom(seq: u32, zoom: f64, anchor: (f64, f64)) {
    PENDING.with(|p| *p.borrow_mut() = Some(Pending { seq, zoom, anchor }));
    if FRAME_REQUESTED.get() {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    FRAME.with(|f| {
        let mut f = f.borrow_mut();
        let frame = f.get_or_insert_with(|| {
            Closure::new(|| {
                FRAME_REQUESTED.set(false);
                if let Some(p) = PENDING.with(|p| p.borrow_mut().take()) {
                    crate::pdf_view::zoom_to(p.seq, p.zoom, Some(p.anchor));
                }
            })
        });
        if window
            .request_animation_frame(frame.as_ref().unchecked_ref())
            .is_ok()
        {
            FRAME_REQUESTED.set(true);
        }
    });
}

// ───────────── ホイール ─────────────

fn on_wheel(seq: u32, ev: &WheelEvent) {
    if !(ev.ctrl_key() || ev.meta_key()) {
        return;
    }
    // ブラウザのページ全体の拡大をさせない
    ev.prevent_default();
    let Some(zoom) = target_zoom(seq) else {
        return;
    };
    let next = wheel_zoom(zoom, ev.delta_y(), ev.delta_mode());
    request_zoom(
        seq,
        next,
        (f64::from(ev.client_x()), f64::from(ev.client_y())),
    );
}

// ───────────── Safari のトラックパッドのピンチ（gesture*） ─────────────

fn number(ev: &JsValue, key: &str) -> Option<f64> {
    Reflect::get(ev, &JsValue::from_str(key))
        .ok()?
        .as_f64()
        .filter(|v| v.is_finite())
}

fn on_gesture_start(seq: u32, ev: &JsValue) {
    // ブラウザ自体の拡大はさせない（iOS では指のピンチを touch* で扱うので、ここでは拡大しない）
    prevent(ev);
    if PINCH.with(|p| p.borrow().is_some()) {
        return;
    }
    GESTURE.set(target_zoom(seq).map(|z| (seq, z)));
}

fn on_gesture_change(seq: u32, ev: &JsValue) {
    prevent(ev);
    let Some((s, start)) = GESTURE.get().filter(|(s, _)| *s == seq) else {
        return;
    };
    if PINCH.with(|p| p.borrow().is_some()) {
        return;
    }
    let (Some(scale), Some(x), Some(y)) = (
        number(ev, "scale"),
        number(ev, "clientX"),
        number(ev, "clientY"),
    ) else {
        return;
    };
    request_zoom(s, clamp_zoom(start * scale), (x, y));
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

fn on_touch_start(seq: u32, root: &HtmlElement, ev: &TouchEvent) {
    let touches = ev.touches();
    if touches.length() > 2 {
        // 3 本目の指: その時点の拡大率で終える（指の距離の基準がずれて拡大率が跳ねないように）
        finish_pinch(root);
        return;
    }
    let Some((distance, center)) = two_fingers(&touches) else {
        return;
    };
    let Some(zoom) = target_zoom(seq) else {
        return;
    };
    if ev.cancelable() {
        ev.prevent_default();
    }
    GESTURE.set(None);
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

fn on_touch_move(seq: u32, root: &HtmlElement, ev: &TouchEvent) {
    let Some((distance, _)) = two_fingers(&ev.touches()) else {
        return;
    };
    let preview = PINCH.with(|p| {
        let mut p = p.borrow_mut();
        let pinch = p.as_mut().filter(|p| p.seq == seq)?;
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
    finish_pinch(root);
}

/// ピンチを終え、引き伸ばしを外して、指の中心を保って新しい拡大率で描き直す。
fn finish_pinch(root: &HtmlElement) {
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
/// 「;」は日本語配列で「＋」のキー（Shift なしの Ctrl+; をブラウザも拡大に使う）。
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
        let tag = el.tag_name().to_ascii_lowercase();
        tag == "body"
            || (el.closest("#paper").ok().flatten().is_some()
                && !matches!(tag.as_str(), "input" | "textarea" | "select"))
    });
    if in_paper_or_body && crate::pdf_view::zoom_step(dir) {
        ev.prevent_default();
    }
}
