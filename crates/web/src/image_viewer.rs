//! 図の拡大ビューア（#71）。論文（HTML）の図をクリックしたときと、PDF の画像を押したとき（pdf_app.rs）に、
//! 画面いっぱいの重ねた表示で見せる。
//!
//! - ホイール・2 本指のピンチ・＋／−で、ポインタ（指）の位置を中心に拡大縮小する（計算は shared の zoom.rs）
//! - ドラッグで動かす。ダブルクリック（ダブルタップ）で「画面に合わせる」と「2 倍」を切り替える
//! - Esc・✕・図の外のクリックで閉じる
//! - 中身は <img>（HTML の図）か <canvas>（PDF から切り出した画像）。CSS の transform で動かすだけで描き直さない
//! - 出し方は「上に出す」（既定。下で論文を読みながら見られる。下の端のつまみで高さを変える）と「全画面」を
//!   切り替えられ、どちらも高さと一緒にこの端末に保存する（#74）

use std::cell::RefCell;
use std::collections::HashMap;

use paper_reader_shared::zoom::{ViewerLayout, clamp_dock, fit_scale, parse_dock, zoom_at};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{
    AddEventListenerOptions, Document, Element, Event, HtmlElement, HtmlImageElement,
    KeyboardEvent, PointerEvent, WheelEvent,
};

const ROOT_ID: &str = "image-viewer";
const LAYOUT_KEY: &str = "paper-reader.viewer-layout";
const DOCK_KEY: &str = "paper-reader.viewer-dock";
/// ホイール 1 目盛り（100px）あたりの拡大
const WHEEL_SPEED: f32 = 0.0015;
/// ボタンで変える倍率
const STEP: f32 = 1.25;
/// これ以上動いたらドラッグ（外のクリックで閉じない）
const DRAG_SLOP: f32 = 4.0;

#[derive(Default)]
struct Viewer {
    root: Option<HtmlElement>,
    stage: Option<HtmlElement>,
    content: Option<HtmlElement>,
    level: Option<HtmlElement>,
    /// 中身の大きさ（CSS の画素）
    size: (f32, f32),
    scale: f32,
    tx: f32,
    ty: f32,
    /// 押している指・ポインタ（id → 位置）
    pointers: HashMap<i32, (f32, f32)>,
    /// 上に出したときの高さを変えている途中か・変えた高さ（画面の高さに対する割合）
    resizing: bool,
    dock: f32,
    /// ドラッグ・ピンチの前の位置と、2 本の指の距離
    last: Option<(f32, f32)>,
    last_distance: Option<f32>,
    moved: f32,
}

thread_local! {
    static VIEWER: RefCell<Viewer> = RefCell::new(Viewer { scale: 1.0, ..Default::default() });
}

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

fn with<R>(f: impl FnOnce(&mut Viewer) -> R) -> R {
    VIEWER.with(|v| f(&mut v.borrow_mut()))
}

/// 論文（#paper）の図をクリックしたら開くようにする。
pub fn init() -> Result<(), String> {
    let doc = document().ok_or("document が取得できません")?;
    let paper = doc
        .get_element_by_id("paper")
        .ok_or("#paper がありません")?;
    let on_click = Closure::<dyn FnMut(Event)>::new(|ev: Event| {
        let Some(img) = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlImageElement>().ok())
        else {
            return;
        };
        // リンクの中の画像（数式の画像など）はリンクのまま
        if img.closest("a").ok().flatten().is_some() || img.natural_width() < 24 {
            return;
        }
        ev.prevent_default();
        open_image(&img.current_src(), &img.alt());
        let caption = img
            .closest("figure")
            .ok()
            .flatten()
            .and_then(|f| f.query_selector("figcaption").ok().flatten())
            .map(|c| {
                crate::formula::element_text(&c)
                    .unwrap_or_else(|| c.text_content().unwrap_or_default())
            })
            .unwrap_or_else(|| img.alt());
        CAPTION.with(|c| *c.borrow_mut() = paper_reader_shared::normalize_whitespace(&caption));
    });
    paper
        .add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .map_err(|_| "click を購読できません")?;
    on_click.forget();
    Ok(())
}

/// 画像（URL）を開く。
pub fn open_image(src: &str, alt: &str) {
    let Some(doc) = document() else { return };
    let Ok(img) = doc
        .create_element("img")
        .map(|e| e.unchecked_into::<HtmlImageElement>())
    else {
        return;
    };
    img.set_alt(alt);
    img.set_draggable(false);
    // 読み込みが終わったときに、まだこの画像を見せていれば大きさを合わせる（閉じた・ほかを開いたなら何もしない）
    let current = {
        let img = img.clone();
        move || {
            with(|v| {
                v.content
                    .as_ref()
                    .is_some_and(|c| c.is_same_node(Some(&img)))
            })
        }
    };
    let on_load = Closure::once_into_js({
        let img = img.clone();
        let current = current.clone();
        move || {
            if !current() {
                return;
            }
            let size = (img.natural_width() as f32, img.natural_height() as f32);
            with(|v| v.size = size);
            fit();
        }
    });
    img.set_onload(Some(on_load.unchecked_ref()));
    let on_error = Closure::once_into_js(move || {
        if current() {
            show_message("図を読み込めませんでした");
        }
    });
    img.set_onerror(Some(on_error.unchecked_ref()));
    img.set_src(src);
    show(img.unchecked_into(), (0.0, 0.0));
}

/// 描いたもの（PDF から切り出した画像）を開く。`size` は表示の大きさ（CSS の画素）。
pub fn open_element(el: HtmlElement, size: (f32, f32)) {
    CAPTION.with(|c| c.borrow_mut().clear());
    show(el, size);
    fit();
}

fn show(content: HtmlElement, size: (f32, f32)) {
    if let Err(e) = ensure_root() {
        log::warn!("図を拡大できません: {e}");
        return;
    }
    let _ = content.class_list().add_1("image-viewer-content");
    with(|v| {
        if let Some(stage) = &v.stage {
            stage.replace_children_with_node_1(&content);
        }
        v.content = Some(content);
        v.size = size;
        v.scale = 1.0;
        v.tx = 0.0;
        v.ty = 0.0;
        v.pointers.clear();
        if let Some(root) = &v.root {
            root.set_hidden(false);
            let _ = root.focus();
        }
    });
    apply_layout();
}

fn load(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

fn save(key: &str, value: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(key, value);
    }
}

fn layout() -> ViewerLayout {
    ViewerLayout::parse(load(LAYOUT_KEY).as_deref())
}

/// 出し方と高さを当てる（上に出すときは高さを CSS 変数に。切り替えボタンの表示も合わせる）。
fn apply_layout() {
    let layout = layout();
    let dock = parse_dock(load(DOCK_KEY).as_deref());
    with(|v| {
        let Some(root) = &v.root else { return };
        let docked = layout == ViewerLayout::Docked;
        let _ = root.class_list().toggle_with_force("docked", docked);
        let _ = root
            .style()
            .set_property("--viewer-h", &format!("{}vh", dock * 100.0));
        if let Ok(Some(b)) = root.query_selector(".image-viewer-layout") {
            let (label, tip) = if docked {
                ("全画面", "全画面にする")
            } else {
                ("上に表示", "上に出して、下で論文を読めるようにする")
            };
            b.set_text_content(Some(label));
            let _ = b.set_attribute("title", tip);
            let _ = b.set_attribute("aria-label", tip);
        }
    });
}

fn toggle_layout() {
    let next = match layout() {
        ViewerLayout::Docked => ViewerLayout::Full,
        ViewerLayout::Full => ViewerLayout::Docked,
    };
    save(LAYOUT_KEY, next.as_str());
    apply_layout();
    fit();
}

// ───────────── 上に出したときの高さ（下の端のつまみ） ─────────────

fn on_resize_down(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<PointerEvent>() else {
        return;
    };
    if let Some(t) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) {
        let _ = t.set_pointer_capture(ev.pointer_id());
    }
    ev.prevent_default();
    with(|v| v.resizing = true);
}

fn on_resize_move(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<PointerEvent>() else {
        return;
    };
    if !with(|v| v.resizing) {
        return;
    }
    let Some(inner) = web_sys::window().and_then(|w| w.inner_height().ok()?.as_f64()) else {
        return;
    };
    with(|v| {
        if let Some(root) = &v.root {
            let top = root.get_bounding_client_rect().top();
            let fraction = clamp_dock(((f64::from(ev.client_y()) - top) / inner) as f32);
            v.dock = fraction;
            let _ = root
                .style()
                .set_property("--viewer-h", &format!("{}vh", fraction * 100.0));
        }
    });
}

fn on_resize_up(_: &Event) {
    let (was, dock) = with(|v| (std::mem::replace(&mut v.resizing, false), v.dock));
    if was {
        save(DOCK_KEY, &dock.to_string());
        fit();
    }
}

/// 文字だけを見せる（PDF の図を描いている間・描けなかったとき）。
pub fn show_message(text: &str) {
    let Some(doc) = document() else { return };
    let Ok(el) = doc
        .create_element("div")
        .map(|e| e.unchecked_into::<HtmlElement>())
    else {
        return;
    };
    el.set_text_content(Some(text));
    let _ = el.class_list().add_1("image-viewer-message");
    show(el, (360.0, 80.0));
    fit();
}

/// 開いているか。
pub fn is_open() -> bool {
    with(|v| v.root.as_ref().is_some_and(|r| !r.hidden()))
}

pub fn close() {
    with(|v| {
        if let Some(root) = &v.root {
            root.set_hidden(true);
        }
        if let Some(stage) = &v.stage {
            stage.replace_children_with_node_0();
        }
        v.content = None;
        v.pointers.clear();
    });
}

/// 表示の大きさ（CSS の画素）。
fn stage_size(v: &Viewer) -> (f32, f32) {
    v.stage.as_ref().map_or((0.0, 0.0), |s| {
        (s.client_width() as f32, s.client_height() as f32)
    })
}

/// 画面に合わせて真ん中に置く。
fn fit() {
    with(|v| {
        let (vw, vh) = stage_size(v);
        let (w, h) = v.size;
        let s = fit_scale(w, h, vw * 0.94, vh * 0.94);
        v.scale = s;
        v.tx = (vw - w * s) / 2.0;
        v.ty = (vh - h * s) / 2.0;
        apply(v);
    });
}

fn apply(v: &Viewer) {
    if let Some(c) = &v.content {
        let style = c.style();
        let _ = style.set_property("width", &format!("{}px", v.size.0));
        let _ = style.set_property("height", &format!("{}px", v.size.1));
        let _ = style.set_property(
            "transform",
            &format!("translate({}px, {}px) scale({})", v.tx, v.ty, v.scale),
        );
    }
    if let Some(level) = &v.level {
        level.set_text_content(Some(&format!("{}%", (v.scale * 100.0).round())));
    }
}

/// (px, py)（表示の中の位置）を中心に `factor` 倍する。
fn zoom(factor: f32, at: Option<(f32, f32)>) {
    with(|v| {
        let (vw, vh) = stage_size(v);
        let (px, py) = at.unwrap_or((vw / 2.0, vh / 2.0));
        (v.scale, v.tx, v.ty) = zoom_at(v.scale, v.tx, v.ty, factor, px, py);
        apply(v);
    });
}

/// 表示の中の位置（ポインタの画面の座標から）。
fn local(v: &Viewer, x: f32, y: f32) -> (f32, f32) {
    v.stage.as_ref().map_or((x, y), |s| {
        let r = s.get_bounding_client_rect();
        (x - r.left() as f32, y - r.top() as f32)
    })
}

const ROOT_HTML: &str = r#"
<div class="image-viewer-bar">
  <button type="button" data-viewer="layout" class="image-viewer-layout"></button>
  <button type="button" data-viewer="out" title="縮小" aria-label="縮小">−</button>
  <button type="button" data-viewer="fit" class="image-viewer-level" title="画面に合わせる">100%</button>
  <button type="button" data-viewer="in" title="拡大" aria-label="拡大">＋</button>
  <span class="image-viewer-hint">ホイール・ピンチで拡大、ドラッグで移動、ダブルクリックで切り替え</span>
  <button type="button" data-viewer="explain" title="図の軸・比べ方・読み取れることを AI が説明します">読み解く</button>
  <button type="button" data-viewer="close" title="閉じる（Esc）" aria-label="閉じる">✕</button>
</div>
<div class="image-viewer-stage"></div>
<div class="image-viewer-resize" role="separator" aria-orientation="horizontal" title="ドラッグで高さを変える"></div>
"#;

/// 重ねる表示を作る（1 度だけ）。
fn ensure_root() -> Result<(), String> {
    if with(|v| v.root.is_some()) {
        return Ok(());
    }
    let doc = document().ok_or("document が取得できません")?;
    let root: HtmlElement = doc
        .create_element("div")
        .map_err(|_| "作れません")?
        .unchecked_into();
    root.set_id(ROOT_ID);
    root.set_inner_html(ROOT_HTML);
    root.set_hidden(true);
    root.set_tab_index(-1);
    let _ = root.set_attribute("role", "dialog");
    let _ = root.set_attribute("aria-label", "図の拡大");
    let _ = root.set_attribute("lang", "ja");
    doc.body()
        .ok_or("body がありません")?
        .append_child(&root)
        .map_err(|_| "置けません")?;
    let stage: HtmlElement = root
        .query_selector(".image-viewer-stage")
        .ok()
        .flatten()
        .ok_or("表示の場所がありません")?
        .unchecked_into();
    let level = root
        .query_selector(".image-viewer-level")
        .ok()
        .flatten()
        .map(|e| e.unchecked_into::<HtmlElement>());
    listen(&root, "click", on_button)?;
    listen(&root, "keydown", on_key)?;
    listen(&stage, "wheel", on_wheel)?;
    listen(&stage, "pointerdown", on_down)?;
    listen(&stage, "pointermove", on_move)?;
    listen(&stage, "pointerup", on_up)?;
    listen(&stage, "pointercancel", on_up)?;
    listen(&stage, "dblclick", on_dblclick)?;
    if let Some(handle) = root.query_selector(".image-viewer-resize").ok().flatten() {
        listen(&handle, "pointerdown", on_resize_down)?;
        listen(&handle, "pointermove", on_resize_move)?;
        listen(&handle, "pointerup", on_resize_up)?;
        listen(&handle, "pointercancel", on_resize_up)?;
    }
    with(|v| {
        v.root = Some(root);
        v.stage = Some(stage);
        v.level = level;
    });
    Ok(())
}

/// preventDefault するので passive にしない。重ねる表示はページがあるあいだ使うので、関数は解放しない。
fn listen(el: &Element, kind: &str, f: fn(&Event)) -> Result<(), String> {
    let closure = Closure::<dyn FnMut(Event)>::new(move |ev: Event| f(&ev));
    let options = AddEventListenerOptions::new();
    options.set_passive(false);
    el.add_event_listener_with_callback_and_add_event_listener_options(
        kind,
        closure.as_ref().unchecked_ref(),
        &options,
    )
    .map_err(|_| format!("{kind} を購読できません"))?;
    closure.forget();
    Ok(())
}

fn on_button(ev: &Event) {
    let target = ev.target().and_then(|t| t.dyn_into::<Element>().ok());
    let action = target
        .as_ref()
        .and_then(|t| t.closest("[data-viewer]").ok().flatten())
        .and_then(|b| b.get_attribute("data-viewer"));
    match action.as_deref() {
        Some("in") => zoom(STEP, None),
        Some("out") => zoom(1.0 / STEP, None),
        Some("fit") => fit(),
        Some("close") => close(),
        Some("layout") => toggle_layout(),
        Some("explain") => ask_explain(),
        _ => {
            // 全画面のときは、図の外（表示の地）を押したら閉じる。上に出しているときは閉じない（下の論文を読むため）。
            // 動かしたあとの離しは閉じない
            let on_stage = target.is_some_and(|t| t.class_list().contains("image-viewer-stage"));
            if on_stage && layout() == ViewerLayout::Full && with(|v| v.moved) <= DRAG_SLOP {
                close();
            }
        }
    }
}

// ───────────── 読み解く（図を画像にして右ペインに渡す） ─────────────

/// 送る画像の長い辺（画素）と JPEG の質
const EXPLAIN_MAX_PX: f64 = 1280.0;
const EXPLAIN_QUALITY: f64 = 0.88;

thread_local! {
    static CAPTION: RefCell<String> = const { RefCell::new(String::new()) };
    static EXPLAIN: RefCell<Vec<Figure>> = const { RefCell::new(Vec::new()) };
}

/// 会話に付ける図。
pub struct Figure {
    /// 送る画像（JPEG の data URL）
    pub image: String,
    pub caption: String,
    /// 画面に出す小さな画像
    pub preview: eframe::egui::ColorImage,
}

/// 画面に出す画像の長い辺（画素）
const PREVIEW_MAX_PX: f64 = 640.0;

/// 「読み解く」が押された図。取り出すと消える。
pub fn take_explain() -> Vec<Figure> {
    EXPLAIN.with(|e| std::mem::take(&mut *e.borrow_mut()))
}

fn ask_explain() {
    let Some(content) = with(|v| v.content.clone()) else {
        return;
    };
    let caption = CAPTION.with(|c| c.borrow().clone());
    match figure(&content, caption) {
        Ok(f) => {
            EXPLAIN.with(|e| *e.borrow_mut() = vec![f]);
            // 重ねた表示は右ペインの説明を隠すので閉じる（図は本文に見えている）
            close();
            crate::app_chrome::repaint();
        }
        Err(e) => log::warn!("図を画像にできません: {e}"),
    }
}

/// 読み込んだ図（<img> か <canvas>）から、送る画像と画面に出す画像を作る。
pub fn figure(content: &HtmlElement, caption: String) -> Result<Figure, String> {
    let (large, _) = raster(content, EXPLAIN_MAX_PX)?;
    let image = large
        .to_data_url_with_type_and_encoder_options("image/jpeg", &EXPLAIN_QUALITY.into())
        .map_err(|_| "図を画像にできません")?;
    let (small, ctx) = raster(content, PREVIEW_MAX_PX)?;
    let (w, h) = (small.width(), small.height());
    let pixels = ctx
        .get_image_data(0.0, 0.0, f64::from(w), f64::from(h))
        .map_err(|_| "図の画素を読めません")?
        .data();
    Ok(Figure {
        image,
        caption,
        preview: eframe::egui::ColorImage::from_rgba_unmultiplied(
            [w as usize, h as usize],
            &pixels,
        ),
    })
}

/// 図を、白地の canvas に長い辺 `max` まで縮めて描く（透明な図も読めるように）。
fn raster(
    content: &HtmlElement,
    max: f64,
) -> Result<
    (
        web_sys::HtmlCanvasElement,
        web_sys::CanvasRenderingContext2d,
    ),
    String,
> {
    let img = content.dyn_ref::<HtmlImageElement>();
    let canvas = content.dyn_ref::<web_sys::HtmlCanvasElement>();
    let (w, h) = match (img, canvas) {
        (Some(i), _) => (f64::from(i.natural_width()), f64::from(i.natural_height())),
        (_, Some(c)) => (f64::from(c.width()), f64::from(c.height())),
        _ => return Err("図がありません".into()),
    };
    if w < 1.0 || h < 1.0 {
        return Err("図の大きさが分かりません".into());
    }
    let scale = (max / w.max(h)).min(1.0);
    let (tw, th) = ((w * scale).round(), (h * scale).round());
    let err = |_| "図を描けません".to_string();
    let out: web_sys::HtmlCanvasElement = document()
        .ok_or("document がありません")?
        .create_element("canvas")
        .map_err(err)?
        .unchecked_into();
    out.set_width(tw as u32);
    out.set_height(th as u32);
    let ctx: web_sys::CanvasRenderingContext2d = out
        .get_context("2d")
        .map_err(err)?
        .ok_or("描く場所を作れません")?
        .unchecked_into();
    ctx.set_fill_style_str("#ffffff");
    ctx.fill_rect(0.0, 0.0, tw, th);
    match (img, canvas) {
        (Some(i), _) => ctx.draw_image_with_html_image_element_and_dw_and_dh(i, 0.0, 0.0, tw, th),
        (_, Some(c)) => ctx.draw_image_with_html_canvas_element_and_dw_and_dh(c, 0.0, 0.0, tw, th),
        _ => Ok(()),
    }
    .map_err(err)?;
    Ok((out, ctx))
}

fn on_key(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<KeyboardEvent>() else {
        return;
    };
    match ev.key().as_str() {
        "Escape" => close(),
        "+" | "=" => zoom(STEP, None),
        "-" => zoom(1.0 / STEP, None),
        "0" => fit(),
        _ => return,
    }
    ev.prevent_default();
    ev.stop_propagation();
}

fn on_wheel(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<WheelEvent>() else {
        return;
    };
    ev.prevent_default();
    let dy = ev.delta_y() as f32 * if ev.delta_mode() == 1 { 16.0 } else { 1.0 };
    let factor = (-dy * WHEEL_SPEED).exp();
    let at = with(|v| local(v, ev.client_x() as f32, ev.client_y() as f32));
    zoom(factor, Some(at));
}

fn on_down(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<PointerEvent>() else {
        return;
    };
    if let Some(t) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) {
        let _ = t.set_pointer_capture(ev.pointer_id());
    }
    with(|v| {
        let p = local(v, ev.client_x() as f32, ev.client_y() as f32);
        v.pointers.insert(ev.pointer_id(), p);
        v.last = Some(p);
        v.last_distance = None;
        if v.pointers.len() == 1 {
            v.moved = 0.0;
        }
    });
}

fn on_move(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<PointerEvent>() else {
        return;
    };
    with(|v| {
        if !v.pointers.contains_key(&ev.pointer_id()) {
            return;
        }
        let p = local(v, ev.client_x() as f32, ev.client_y() as f32);
        v.pointers.insert(ev.pointer_id(), p);
        let pts: Vec<(f32, f32)> = v.pointers.values().copied().collect();
        if let [a, b] = pts[..] {
            // 2 本の指: 距離の変わり方で拡大し、中心を保つ
            let d = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
            let c = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            if let Some(prev) = v.last_distance.filter(|p| *p > 0.0) {
                (v.scale, v.tx, v.ty) = zoom_at(v.scale, v.tx, v.ty, d / prev, c.0, c.1);
            }
            v.last_distance = Some(d);
            v.moved += DRAG_SLOP + 1.0;
        } else if let Some((lx, ly)) = v.last {
            v.tx += p.0 - lx;
            v.ty += p.1 - ly;
            v.moved += (p.0 - lx).abs() + (p.1 - ly).abs();
        }
        v.last = Some(p);
        apply(v);
    });
    ev.prevent_default();
}

fn on_up(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<PointerEvent>() else {
        return;
    };
    with(|v| {
        v.pointers.remove(&ev.pointer_id());
        v.last = v.pointers.values().next().copied();
        v.last_distance = None;
    });
}

fn on_dblclick(ev: &Event) {
    let Some(ev) = ev.dyn_ref::<web_sys::MouseEvent>() else {
        return;
    };
    ev.prevent_default();
    let (vw, vh, w, h, scale) = with(|v| {
        let (vw, vh) = stage_size(v);
        (vw, vh, v.size.0, v.size.1, v.scale)
    });
    let fitted = fit_scale(w, h, vw * 0.94, vh * 0.94);
    if (scale - fitted).abs() < 0.01 {
        let at = with(|v| local(v, ev.client_x() as f32, ev.client_y() as f32));
        zoom(2.0 * fitted / scale, Some(at));
    } else {
        fit();
    }
}
