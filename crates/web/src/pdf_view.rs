//! アップロードした PDF: 一覧（検索タブの「📄 PDF」）と、左ペインへの表示（PDF.js）。
//!
//! - PDF.js は Mac のサーバーが /pdfjs/ で配信する（scripts/fetch_pdfjs.py）。端末から外部へはアクセスしない
//! - PDF を開くまで PDF.js は読み込まない（開くときに import() で読む）
//! - ページは画面に近づいたものから描く。各ページに文字のレイヤー（透明な文字）を重ね、
//!   いつもの論文と同じように語・文を選べるようにする（選んだ文字は dom.rs の選択の監視が拾う）
//! - 上の道具の行で拡大・縮小（幅に合わせた大きさが 100%）と、ページの色（自動・暗く・白）を変えられる。
//!   どちらも localStorage に保存し、次に開く PDF にも使う。暗くするのは描いたページを CSS の filter で
//!   反転するだけで、描き直さない（paper.css の .pdf-doc[data-dark]）
//! - Ctrl（⌘）＋ホイール・トラックパッドのピンチ・2 本指のピンチ・Ctrl（⌘）＋ ＋／−／0 でも拡大・縮小する（pdf_gesture.rs）。
//!   ポインタ（指の中心）の下の位置を保ち、動かしている間は今の絵を引き伸ばして見せ、止まってから描き直す
//! - 画面の倍率どおりの解像度（最大 3 倍）で描き、離れたページの絵は捨ててメモリを抑える
//! - 埋め込んでいないフォントと日本語などの CMap は、PDF.js のデータ（/pdfjs/standard_fonts/・/pdfjs/cmaps/）で描く

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use eframe::egui::{self, RichText};
use js_sys::{Array, Function, Object, Promise, Reflect};
use paper_reader_shared::pdf::{PdfItem, PdfListResponse};
use paper_reader_shared::zoom::{
    MAX_ZOOM, MIN_ZOOM, clamp_zoom, parse_saved_zoom, render_ratio, step_zoom, zoom_label,
};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Document, HtmlButtonElement, HtmlCanvasElement, HtmlElement, HtmlInputElement,
    IntersectionObserver, IntersectionObserverEntry, IntersectionObserverInit,
};

use crate::state::SharedRef;
use crate::theme::{self, Palette};

const PDFJS_URL: &str = "/pdfjs/build/pdf.min.mjs";
const WORKER_URL: &str = "/pdfjs/build/pdf.worker.min.mjs";
const CSS_URL: &str = "/pdfjs/web/pdf_viewer.css";
/// 埋め込んでいない標準のフォントと CMap（scripts/fetch_pdfjs.py が置く）
const STANDARD_FONTS_URL: &str = "/pdfjs/standard_fonts/";
const CMAPS_URL: &str = "/pdfjs/cmaps/";
/// 拡大率を変えてから描き直すまで待つ時間（ホイール・ピンチの途中で何度も描かない）
const RERENDER_DELAY_MS: i32 = 150;
/// ページの色: アプリの配色に合わせる・いつも暗く・いつも白（paper.css の data-dark の値）
const DARK_MODES: [&str; 3] = ["auto", "on", "off"];
/// iOS の Safari は大きすぎる canvas を描けないので、1 ページの画素数を抑える
const MAX_CANVAS_PIXELS: f64 = 16_000_000.0;

const ZOOM_KEY: &str = "pdf-zoom";
const DARK_KEY: &str = "pdf-dark";

#[derive(Default)]
struct ListState {
    list: Option<PdfListResponse>,
    loading: bool,
    stale: bool,
    busy: bool,
    /// まとめてアップロード中の進み具合（送り終えた数, 全体の数, 送っているファイル名）
    progress: Option<(u32, u32, String)>,
    message: Option<(bool, String)>,
    /// 題名を変えている PDF と、入力中の題名
    renaming: Option<(i64, String)>,
    /// 削除を確かめている PDF
    confirm_delete: Option<i64>,
}

thread_local! {
    /// 読み込んだ PDF.js のモジュール
    static PDFJS: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    /// 表示中の PDF
    static CURRENT: RefCell<Option<Rc<Viewer>>> = const { RefCell::new(None) };
    /// 開き直す・閉じるたびに増やす。古い読み込み・描画は自分の番号と違えば手を止める
    static OPEN_SEQ: Cell<u32> = const { Cell::new(0) };
    static LIST: RefCell<ListState> = RefCell::new(ListState { stale: true, ..Default::default() });
}

fn with_list<R>(f: impl FnOnce(&mut ListState) -> R) -> R {
    LIST.with(|l| f(&mut l.borrow_mut()))
}

/// PDF の一覧を次に表示するときに読み直す（サーバーが論文の PDF を取ってきて保存したときなど）。
pub fn mark_list_stale() {
    with_list(|l| l.stale = true);
}

fn js_error(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|err| String::from(err.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

// ───────────── JS のオブジェクトを扱う小さな道具 ─────────────

fn get(obj: &JsValue, key: &str) -> Result<JsValue, String> {
    Reflect::get(obj, &JsValue::from_str(key)).map_err(|e| js_error(&e))
}

fn set(obj: &JsValue, key: &str, value: &JsValue) -> Result<(), String> {
    Reflect::set(obj, &JsValue::from_str(key), value)
        .map(|_| ())
        .map_err(|e| js_error(&e))
}

fn get_f64(obj: &JsValue, key: &str) -> Result<f64, String> {
    get(obj, key)?
        .as_f64()
        .ok_or_else(|| format!("PDF.js の {key} が数ではありません"))
}

/// `obj.name(...args)` を呼ぶ（this は obj）。
fn call(obj: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let f: Function = get(obj, name)?
        .dyn_into()
        .map_err(|_| format!("PDF.js に {name} がありません"))?;
    let args: Array = args.iter().collect();
    f.apply(obj, &args).map_err(|e| js_error(&e))
}

async fn await_value(v: JsValue) -> Result<JsValue, String> {
    match v.dyn_into::<Promise>() {
        Ok(p) => JsFuture::from(p).await.map_err(|e| js_error(&e)),
        Err(v) => Ok(v),
    }
}

/// `{ key: value, ... }` を作る。
fn object(entries: &[(&str, JsValue)]) -> Result<JsValue, String> {
    let o: JsValue = Object::new().into();
    for (k, v) in entries {
        set(&o, k, v)?;
    }
    Ok(o)
}

fn document() -> Result<Document, String> {
    web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| "document がありません".to_string())
}

fn create<T: JsCast>(doc: &Document, tag: &str) -> Result<T, String> {
    doc.create_element(tag)
        .map_err(|e| js_error(&e))?
        .dyn_into::<T>()
        .map_err(|_| format!("<{tag}> を作れません"))
}

fn set_style(el: &HtmlElement, name: &str, value: &str) {
    if let Err(e) = el.style().set_property(name, value) {
        log::warn!("style {name} を設定できません: {}", js_error(&e));
    }
}

/// style の `width` などの px の値（無ければ 0）。
fn style_px(el: &HtmlElement, name: &str) -> f64 {
    el.style()
        .get_property_value(name)
        .ok()
        .and_then(|v| v.trim_end_matches("px").parse().ok())
        .unwrap_or(0.0)
}

fn px(v: f64) -> String {
    format!("{v}px")
}

// ───────────── 設定（localStorage） ─────────────

fn load_setting(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

fn save_setting(key: &str, value: &str) {
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(key, value);
    }
}

fn saved_zoom() -> f64 {
    parse_saved_zoom(load_setting(ZOOM_KEY).as_deref()).unwrap_or(1.0)
}

fn saved_dark() -> &'static str {
    let v = load_setting(DARK_KEY);
    DARK_MODES
        .into_iter()
        .find(|m| v.as_deref() == Some(*m))
        .unwrap_or("auto")
}

fn next_dark(mode: &str) -> &'static str {
    let i = DARK_MODES.iter().position(|m| *m == mode).unwrap_or(0);
    DARK_MODES[(i + 1) % DARK_MODES.len()]
}

fn dark_label(mode: &str) -> (&'static str, &'static str) {
    match mode {
        "on" => ("🌙 暗く", "ページの色: いつも暗くする（押すと「白」）"),
        "off" => ("☀ 白", "ページの色: いつも白（押すと「自動」）"),
        _ => (
            "◐ 自動",
            "ページの色: アプリの配色に合わせる（押すと「暗く」）",
        ),
    }
}

// ───────────── 表示 ─────────────

/// PDF.js を読み込む（1 度だけ）。
async fn pdfjs() -> Result<JsValue, String> {
    if let Some(m) = PDFJS.with(|g| g.borrow().clone()) {
        return Ok(m);
    }
    const MISSING: &str =
        "PDF.js がサーバーにありません（Mac で python3 scripts/fetch_pdfjs.py を実行してください）";
    let import = Function::new_with_args("u", "return import(u)");
    let promise = import
        .call1(&JsValue::NULL, &JsValue::from_str(PDFJS_URL))
        .map_err(|_| MISSING.to_string())?;
    let lib = await_value(promise)
        .await
        .map_err(|_| MISSING.to_string())?;
    set(
        &get(&lib, "GlobalWorkerOptions")?,
        "workerSrc",
        &JsValue::from_str(WORKER_URL),
    )?;
    let doc = document()?;
    let selector = format!("link[href=\"{CSS_URL}\"]");
    if doc.query_selector(&selector).ok().flatten().is_none()
        && let Some(head) = doc.query_selector("head").ok().flatten()
    {
        let link = doc.create_element("link").map_err(|e| js_error(&e))?;
        link.set_attribute("rel", "stylesheet")
            .map_err(|e| js_error(&e))?;
        link.set_attribute("href", CSS_URL)
            .map_err(|e| js_error(&e))?;
        head.append_child(&link).map_err(|e| js_error(&e))?;
    }
    PDFJS.with(|g| *g.borrow_mut() = Some(lib.clone()));
    Ok(lib)
}

fn current_seq() -> u32 {
    OPEN_SEQ.with(Cell::get)
}

fn current() -> Option<Rc<Viewer>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// 表示中の PDF を閉じる（読み込み中のものも止める）。
pub fn close() {
    OPEN_SEQ.with(|s| s.set(s.get().wrapping_add(1)));
    crate::pdf_gesture::reset();
    if let Some(v) = CURRENT.with(|c| c.borrow_mut().take()) {
        v.observer.disconnect();
        if let (Some(t), Some(w)) = (v.state.borrow_mut().settle_timer.take(), web_sys::window()) {
            w.clear_timeout_with_handle(t);
        }
        // 道具の行のボタンは Viewer の持つ関数を呼ぶので、Viewer と一緒に外す
        v.root.remove();
        if let Err(e) = call(&v.doc, "destroy", &[]) {
            log::warn!("PDF を閉じられません: {e}");
        }
    }
}

/// 拡大率と、描いたページ。拡大率を変えるたびに `generation` を増やし、古い大きさで描いている途中のものは捨てる
struct ViewState {
    zoom: f64,
    scale: f64,
    generation: u32,
    rendered: HashSet<u32>,
    /// 拡大率を変えたあと、描き直すのを待っているタイマー（その間は新しく描かない）
    settle_timer: Option<i32>,
}

/// 拡大・縮小とページの色を変える道具の行
struct Toolbar {
    out: HtmlButtonElement,
    level: HtmlButtonElement,
    into: HtmlButtonElement,
    dark: HtmlButtonElement,
}

impl Toolbar {
    fn show_zoom(&self, zoom: f64) {
        self.level.set_text_content(Some(&zoom_label(zoom)));
        self.out.set_disabled(zoom <= MIN_ZOOM + 1e-6);
        self.into.set_disabled(zoom >= MAX_ZOOM - 1e-6);
    }

    fn show_dark(&self, mode: &str) {
        let (label, title) = dark_label(mode);
        self.dark.set_text_content(Some(label));
        self.dark.set_title(title);
        let _ = self.dark.set_attribute("aria-label", title);
    }
}

/// 表示中の PDF。
struct Viewer {
    lib: JsValue,
    doc: JsValue,
    seq: u32,
    paper: HtmlElement,
    root: HtmlElement,
    pages: Vec<HtmlElement>,
    /// 1 ページ目の拡大率 1 での幅（幅に合わせた大きさを求める）
    base_width: f64,
    state: RefCell<ViewState>,
    observer: IntersectionObserver,
    toolbar: Toolbar,
    /// 監視と道具の行が呼ぶ関数（Viewer は持たず、開いている番号で CURRENT から引く）
    _callbacks: Vec<Closure<dyn FnMut(JsValue)>>,
    _on_intersect: Closure<dyn FnMut(Array, IntersectionObserver)>,
    /// 拡大率を変えてしばらくしたら描き直す
    on_settle: Closure<dyn FnMut()>,
}

impl Viewer {
    fn is_closed(&self) -> bool {
        self.seq != current_seq()
    }

    /// 幅に合わせた大きさ（100%）
    fn fit_scale(&self) -> f64 {
        (f64::from(self.paper.client_width()) - 32.0).max(200.0) / self.base_width
    }

    fn observe_all(&self) {
        for div in &self.pages {
            self.observer.observe(div);
        }
    }

    fn on_intersect(self: &Rc<Self>, entries: Array) {
        for entry in entries.iter() {
            let Ok(entry) = entry.dyn_into::<IntersectionObserverEntry>() else {
                continue;
            };
            let Ok(div) = entry.target().dyn_into::<HtmlElement>() else {
                continue;
            };
            let Some(n) = div
                .get_attribute("data-page")
                .and_then(|v| v.parse::<u32>().ok())
            else {
                continue;
            };
            if !entry.is_intersecting() {
                // 画面から離れたページの絵は捨てる（高い解像度で描くので、残すとメモリが足りなくなる）。近づいたら描き直す
                // 拡大率を変えたあとに残っている、古い大きさの絵も捨てる（描き直しを待つ間は、引き伸ばした絵を見せておく）
                let mut st = self.state.borrow_mut();
                if st.settle_timer.is_none() {
                    st.rendered.remove(&n);
                    drop(st);
                    if div.first_child().is_some() {
                        release_page(&div);
                    }
                }
                continue;
            }
            {
                let mut st = self.state.borrow_mut();
                if st.settle_timer.is_some() || !st.rendered.insert(n) {
                    continue;
                }
            }
            let this = self.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(e) = this.render_page(&div, n).await
                    && !this.is_closed()
                {
                    log::error!("PDF の {n} ページ目を描けません: {e}");
                }
            });
        }
    }

    /// 1 ページを canvas に描き、文字のレイヤーを重ねる。
    async fn render_page(&self, div: &HtmlElement, n: u32) -> Result<(), String> {
        let generation = self.state.borrow().generation;
        // 拡大率が変わった・描いている間に画面から離れて捨てた（rendered から外れた）ものは、描いても置かない
        let stale = || {
            let st = self.state.borrow();
            self.is_closed() || st.generation != generation || !st.rendered.contains(&n)
        };
        let page = await_value(call(&self.doc, "getPage", &[JsValue::from(n)])?).await?;
        if stale() {
            return Ok(());
        }
        let scale = self.state.borrow().scale;
        let viewport = call(&page, "getViewport", &[object(&[("scale", scale.into())])?])?;
        let (w, h) = (get_f64(&viewport, "width")?, get_f64(&viewport, "height")?);
        set_style(div, "width", &px(w));
        set_style(div, "height", &px(h));
        set_style(div, "--scale-factor", &scale.to_string());
        set_style(div, "--total-scale-factor", &scale.to_string());
        set_style(div, "--user-unit", "1");

        let dpr = web_sys::window().map_or(1.0, |w| w.device_pixel_ratio());
        let ratio = render_ratio(dpr, w, h, MAX_CANVAS_PIXELS);
        let html_doc = document()?;
        let canvas: HtmlCanvasElement = create(&html_doc, "canvas")?;
        canvas.set_width((w * ratio).floor() as u32);
        canvas.set_height((h * ratio).floor() as u32);
        set_style(&canvas, "width", &px(w));
        set_style(&canvas, "height", &px(h));
        let context = canvas
            .get_context("2d")
            .map_err(|e| js_error(&e))?
            .ok_or("canvas の 2d を使えません")?;
        let transform = if ratio != 1.0 {
            [ratio, 0.0, 0.0, ratio, 0.0, 0.0]
                .into_iter()
                .map(JsValue::from)
                .collect::<Array>()
                .into()
        } else {
            JsValue::NULL
        };
        // 描き終わるまでは前の canvas（拡大率を変えたときは引き伸ばしたもの）を見せておく
        let task = call(
            &page,
            "render",
            &[object(&[
                ("canvasContext", context.into()),
                ("viewport", viewport.clone()),
                ("transform", transform),
            ])?],
        )?;
        await_value(get(&task, "promise")?).await?;
        if stale() {
            return Ok(());
        }
        let text: HtmlElement = create(&html_doc, "div")?;
        text.set_class_name("textLayer");
        if stale() {
            return Ok(());
        }
        div.replace_children_with_node_2(&canvas, &text);

        let text_layer: Function = get(&self.lib, "TextLayer")?
            .dyn_into()
            .map_err(|_| "PDF.js に TextLayer がありません".to_string())?;
        let args: Array = [object(&[
            ("textContentSource", call(&page, "streamTextContent", &[])?),
            ("container", text.into()),
            ("viewport", viewport),
        ])?]
        .into_iter()
        .collect();
        let layer = Reflect::construct(&text_layer, &args).map_err(|e| js_error(&e))?;
        await_value(call(&layer, "render", &[])?).await?;
        Ok(())
    }

    /// 拡大率を変える。`anchor`（画面の座標。None なら表示の真ん中）の下にある位置を保つ。
    /// すぐに今の絵を新しい大きさに引き伸ばし、続けて変えている間は描かず、止まってから見えているページを描き直す。
    fn set_zoom(&self, next: f64, anchor: Option<(f64, f64)>) {
        let next = clamp_zoom(next);
        let next_scale = self.fit_scale() * next;
        let ratio = {
            let mut st = self.state.borrow_mut();
            if (next - st.zoom).abs() < 1e-9 && (next_scale - st.scale).abs() < 1e-6 {
                return;
            }
            let ratio = next_scale / st.scale;
            st.zoom = next;
            st.scale = next_scale;
            // 古い大きさで描いている途中のものは捨てる
            st.generation = st.generation.wrapping_add(1);
            st.rendered.clear();
            ratio
        };
        let anchor = anchor.unwrap_or_else(|| self.view_center());
        let point = self.point_at(anchor);
        let scale = next_scale.to_string();
        for div in &self.pages {
            let w = px(style_px(div, "width") * ratio);
            let h = px(style_px(div, "height") * ratio);
            set_style(div, "width", &w);
            set_style(div, "height", &h);
            // 文字のレイヤーは CSS の変数で大きさが決まるので、すぐ合わせる
            set_style(div, "--scale-factor", &scale);
            set_style(div, "--total-scale-factor", &scale);
            if let Some(canvas) = div
                .query_selector("canvas")
                .ok()
                .flatten()
                .and_then(|c| c.dyn_into::<HtmlElement>().ok())
            {
                set_style(&canvas, "width", &w);
                set_style(&canvas, "height", &h);
            }
        }
        if let Some(point) = point {
            self.keep_point(point, anchor);
        }
        self.toolbar.show_zoom(next);
        self.schedule_rerender();
    }

    /// 表示（#paper）の真ん中の、画面の座標。
    fn view_center(&self) -> (f64, f64) {
        let r = self.paper.get_bounding_client_rect();
        (
            r.left() + f64::from(self.paper.client_width()) / 2.0,
            r.top() + f64::from(self.paper.client_height()) / 2.0,
        )
    }

    /// 画面の座標の下にあるページと、そのページの中の位置（幅・高さに対する割合）。
    fn point_at(&self, (x, y): (f64, f64)) -> Option<(usize, f64, f64)> {
        let i = self
            .pages
            .iter()
            .position(|div| div.get_bounding_client_rect().bottom() >= y)
            .unwrap_or(self.pages.len().checked_sub(1)?);
        let r = self.pages[i].get_bounding_client_rect();
        let frac = |v: f64, start: f64, len: f64| {
            if len > 0.0 {
                ((v - start) / len).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Some((
            i,
            frac(x, r.left(), r.width()),
            frac(y, r.top(), r.height()),
        ))
    }

    /// 大きさを変えたあと、ページの中の同じ位置が画面の座標 `anchor` に来るようにスクロールする。
    fn keep_point(&self, (i, fx, fy): (usize, f64, f64), (x, y): (f64, f64)) {
        let r = self.pages[i].get_bounding_client_rect();
        let dx = r.left() + fx * r.width() - x;
        let dy = r.top() + fy * r.height() - y;
        let paper = &self.paper;
        paper.set_scroll_left((f64::from(paper.scroll_left()) + dx).round() as i32);
        paper.set_scroll_top((f64::from(paper.scroll_top()) + dy).round() as i32);
    }

    /// 少し待ってから描き直す（待っている間に拡大率をまた変えたら、待ち直す）。
    fn schedule_rerender(&self) {
        let Some(window) = web_sys::window() else {
            return;
        };
        if let Some(t) = self.state.borrow_mut().settle_timer.take() {
            window.clear_timeout_with_handle(t);
        }
        match window.set_timeout_with_callback_and_timeout_and_arguments_0(
            self.on_settle.as_ref().unchecked_ref(),
            RERENDER_DELAY_MS,
        ) {
            Ok(t) => self.state.borrow_mut().settle_timer = Some(t),
            Err(_) => self.rerender(),
        }
    }

    /// 見えているページから描き直す（observe し直すと、交わっているものがすぐ通知される）。
    fn rerender(&self) {
        let zoom = {
            let mut st = self.state.borrow_mut();
            st.settle_timer = None;
            st.zoom
        };
        // 止まってから 1 回だけ保存する（ホイールのたびに localStorage に書かない）
        save_setting(ZOOM_KEY, &zoom.to_string());
        self.observer.disconnect();
        self.observe_all();
    }

    fn on_zoom(&self, dir: i32) {
        // 0 は「幅に合わせる」（画面の幅が変わったあとも押せば合わせ直す）
        let zoom = self.state.borrow().zoom;
        self.set_zoom(step_zoom(zoom, dir), None);
    }

    fn toggle_dark(&self) {
        let mode = next_dark(&self.root.get_attribute("data-dark").unwrap_or_default());
        let _ = self.root.set_attribute("data-dark", mode);
        save_setting(DARK_KEY, mode);
        self.toolbar.show_dark(mode);
    }
}

/// ページの絵と文字のレイヤーを捨てる（大きさの枠は残す）。canvas は大きさを 0 にして、すぐにメモリを返す。
fn release_page(div: &HtmlElement) {
    if let Some(canvas) = div
        .query_selector("canvas")
        .ok()
        .flatten()
        .and_then(|c| c.dyn_into::<HtmlCanvasElement>().ok())
    {
        canvas.set_width(0);
        canvas.set_height(0);
    }
    div.replace_children_with_node_0();
}

// ───────────── pdf_gesture.rs から ─────────────

/// 開いている番号 `seq` の PDF の拡大率。
pub(crate) fn zoom_of(seq: u32) -> Option<f64> {
    viewer_of(seq).map(|v| v.state.borrow().zoom)
}

/// 開いている番号 `seq` の PDF の拡大率を変える（`anchor` の下の位置を保つ）。
pub(crate) fn zoom_to(seq: u32, zoom: f64, anchor: Option<(f64, f64)>) {
    if let Some(v) = viewer_of(seq) {
        v.set_zoom(zoom, anchor);
    }
}

/// 表示中の PDF を段階で拡大・縮小する（キーボード）。PDF を表示していなければ false。
pub(crate) fn zoom_step(dir: i32) -> bool {
    let Some(v) = current().filter(|v| !v.is_closed()) else {
        return false;
    };
    v.on_zoom(dir);
    true
}

/// 道具の行のボタンを作って `bar` に足す。押したら `on_click` を呼ぶ。
fn toolbar_button(
    doc: &Document,
    bar: &HtmlElement,
    label: &str,
    title: &str,
    class: Option<&str>,
    on_click: Closure<dyn FnMut(JsValue)>,
    callbacks: &mut Vec<Closure<dyn FnMut(JsValue)>>,
) -> Result<HtmlButtonElement, String> {
    let b: HtmlButtonElement = create(doc, "button")?;
    b.set_type("button");
    b.set_text_content(Some(label));
    if !title.is_empty() {
        b.set_title(title);
        let _ = b.set_attribute("aria-label", title);
    }
    if let Some(class) = class {
        b.set_class_name(class);
    }
    b.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .map_err(|e| js_error(&e))?;
    bar.append_child(&b).map_err(|e| js_error(&e))?;
    callbacks.push(on_click);
    Ok(b)
}

/// 表示中の Viewer（番号 `seq` で開いたもの）を返す。閉じたり開き直したりしていれば None。
fn viewer_of(seq: u32) -> Option<Rc<Viewer>> {
    current().filter(|v| v.seq == seq && !v.is_closed())
}

/// Viewer の関数を呼ぶクリックの関数（閉じたあとは何もしない）。
fn on_viewer(seq: u32, f: fn(&Viewer)) -> Closure<dyn FnMut(JsValue)> {
    Closure::new(move |_: JsValue| {
        if let Some(v) = viewer_of(seq) {
            f(&v);
        }
    })
}

/// `url` の PDF を #paper に描く。ページ数を返す。
pub async fn open(url: &str) -> Result<u32, String> {
    close();
    let seq = current_seq();
    let html_doc = document()?;
    let paper: HtmlElement = html_doc
        .get_element_by_id("paper")
        .ok_or("#paper がありません")?
        .dyn_into()
        .map_err(|_| "#paper がありません".to_string())?;
    let lib = pdfjs().await?;
    let data = crate::api::fetch_pdf_bytes(url).await?;
    let params = object(&[
        ("data", data.into()),
        ("isEvalSupported", JsValue::FALSE),
        ("cMapUrl", JsValue::from_str(CMAPS_URL)),
        ("cMapPacked", JsValue::TRUE),
        ("standardFontDataUrl", JsValue::from_str(STANDARD_FONTS_URL)),
    ])?;
    let task = call(&lib, "getDocument", &[params])?;
    let doc = await_value(get(&task, "promise")?).await?;
    let destroy = |doc: &JsValue| {
        let _ = call(doc, "destroy", &[]);
    };
    if seq != current_seq() {
        destroy(&doc);
        return Ok(0);
    }
    let first = match await_value(call(&doc, "getPage", &[JsValue::from(1)])?).await {
        Ok(p) => p,
        Err(e) => {
            destroy(&doc);
            return Err(e);
        }
    };
    if seq != current_seq() {
        destroy(&doc);
        return Ok(0);
    }
    match build(&html_doc, paper, lib, doc.clone(), seq, &first) {
        Ok(n) => Ok(n),
        Err(e) => {
            destroy(&doc);
            Err(e)
        }
    }
}

/// 道具の行とページの入れ物を作って #paper に置き、近づいたページから描くよう監視を始める。
fn build(
    html_doc: &Document,
    paper: HtmlElement,
    lib: JsValue,
    doc: JsValue,
    seq: u32,
    first: &JsValue,
) -> Result<u32, String> {
    let base = call(first, "getViewport", &[object(&[("scale", 1.0.into())])?])?;
    let (base_w, base_h) = (get_f64(&base, "width")?, get_f64(&base, "height")?);
    let num_pages = get_f64(&doc, "numPages")? as u32;
    let zoom = saved_zoom();
    let dark = saved_dark();

    let root: HtmlElement = create(html_doc, "div")?;
    root.set_class_name("pdf-doc");
    root.set_attribute("data-dark", dark)
        .map_err(|e| js_error(&e))?;
    let bar: HtmlElement = create(html_doc, "div")?;
    bar.set_class_name("pdf-toolbar");
    root.append_child(&bar).map_err(|e| js_error(&e))?;

    let mut pages = Vec::with_capacity(num_pages as usize);
    for n in 1..=num_pages {
        let div: HtmlElement = create(html_doc, "div")?;
        div.set_class_name("pdf-page");
        div.set_attribute("data-page", &n.to_string())
            .map_err(|e| js_error(&e))?;
        root.append_child(&div).map_err(|e| js_error(&e))?;
        pages.push(div);
    }

    let mut callbacks = Vec::new();
    let mut button = |label: &str, title: &str, class: Option<&str>, f: fn(&Viewer)| {
        toolbar_button(
            html_doc,
            &bar,
            label,
            title,
            class,
            on_viewer(seq, f),
            &mut callbacks,
        )
    };
    let toolbar = Toolbar {
        out: button("−", "縮小", None, |v| v.on_zoom(-1))?,
        level: button(
            "100%",
            "幅に合わせる（Ctrl／⌘＋ホイール・ピンチでも拡大・縮小できます）",
            Some("pdf-zoom-level"),
            |v| v.on_zoom(0),
        )?,
        into: button("＋", "拡大", None, |v| v.on_zoom(1))?,
        dark: button("", "", Some("pdf-dark"), Viewer::toggle_dark)?,
    };
    toolbar.show_dark(dark);
    toolbar.show_zoom(zoom);
    crate::pdf_gesture::install(&root, seq, &mut callbacks)?;
    let on_settle = Closure::<dyn FnMut()>::new(move || {
        if let Some(v) = viewer_of(seq) {
            v.rerender();
        }
    });

    let on_intersect = Closure::new(move |entries: Array, _: IntersectionObserver| {
        if let Some(v) = viewer_of(seq) {
            v.on_intersect(entries);
        }
    });
    let init = IntersectionObserverInit::new();
    init.set_root(Some(&paper));
    init.set_root_margin("800px 0px");
    let observer =
        IntersectionObserver::new_with_options(on_intersect.as_ref().unchecked_ref(), &init)
            .map_err(|e| js_error(&e))?;

    let viewer = Rc::new(Viewer {
        lib,
        doc,
        seq,
        paper,
        root,
        pages,
        base_width: base_w,
        state: RefCell::new(ViewState {
            zoom,
            scale: 1.0,
            generation: 0,
            rendered: HashSet::new(),
            settle_timer: None,
        }),
        observer,
        toolbar,
        _callbacks: callbacks,
        _on_intersect: on_intersect,
        on_settle,
    });
    let scale = viewer.fit_scale() * zoom;
    viewer.state.borrow_mut().scale = scale;
    for div in &viewer.pages {
        // 描く前も高さを確保して、スクロールの位置がずれないようにする（1 ページ目の大きさで見積もる）
        set_style(div, "width", &px(base_w * scale));
        set_style(div, "height", &px(base_h * scale));
    }
    viewer.paper.replace_children_with_node_1(&viewer.root);
    CURRENT.with(|c| *c.borrow_mut() = Some(viewer.clone()));
    viewer.observe_all();
    viewer.paper.set_scroll_top(0);
    viewer.paper.set_scroll_left(0);
    Ok(num_pages)
}

/// 画面のいちばん上に見えているページ（1 から）。PDF を表示していなければ None。
pub fn current_page() -> Option<u32> {
    let v = current()?;
    if v.pages.is_empty() {
        return None;
    }
    let top = v.paper.get_bounding_client_rect().top();
    // ページの下の端が画面の上の端より下にある、最初のページ
    let i = v
        .pages
        .iter()
        .position(|div| div.get_bounding_client_rect().bottom() > top + 1.0)
        .unwrap_or(v.pages.len() - 1);
    Some(i as u32 + 1)
}

/// `page` ページ目（1 から）の頭まで移る。範囲の外なら最後か最初のページ。
pub fn scroll_to_page(page: u32) {
    let Some(v) = current() else { return };
    if v.pages.is_empty() {
        return;
    }
    let i = (page.max(1) as usize).min(v.pages.len()) - 1;
    let delta =
        v.pages[i].get_bounding_client_rect().top() - v.paper.get_bounding_client_rect().top();
    v.paper.set_scroll_top(v.paper.scroll_top() + delta as i32);
}

// ───────────── アップロード ─────────────

/// まとめてアップロードした結果
struct UploadResult {
    items: Vec<PdfItem>,
    /// できなかったファイル（ファイル名, 理由）
    errors: Vec<(String, String)>,
}

/// 結果の知らせ（成功か, 文言）。失敗が 1 つでもあれば失敗の色にし、どのファイルが何で失敗したかを並べる。
fn upload_message(r: &UploadResult) -> Option<(bool, String)> {
    if r.errors.is_empty() {
        // 1 つだけならそのまま開くので知らせない
        return (r.items.len() > 1)
            .then(|| (true, format!("{} 件アップロードしました", r.items.len())));
    }
    let mut m = if r.items.is_empty() {
        "アップロードできませんでした".to_string()
    } else {
        format!(
            "{} 件アップロードし、{} 件はできませんでした",
            r.items.len(),
            r.errors.len()
        )
    };
    for (name, error) in &r.errors {
        m.push_str(&format!("\n・{name}: {error}"));
    }
    Some((false, m))
}

/// ファイルを選ぶ画面を出してアップロードする（複数選べる。1 つずつ順に送る）。
/// ファイルを選ぶ画面は押した操作の中で開く必要があるので、ボタンを押したフレームで同期に開く。
fn upload(shared: &SharedRef, ctx: &egui::Context) {
    with_list(|l| l.message = None);
    if let Err(e) = pick_files(shared, ctx) {
        with_list(|l| l.message = Some((false, e)));
    }
}

fn pick_files(shared: &SharedRef, ctx: &egui::Context) -> Result<(), String> {
    let doc = document()?;
    let body = doc.body().ok_or("body がありません")?;
    let input: HtmlInputElement = create(&doc, "input")?;
    input.set_type("file");
    input.set_accept("application/pdf,.pdf");
    input.set_multiple(true);
    set_style(&input, "display", "none");
    body.append_child(&input).map_err(|e| js_error(&e))?;

    // change か cancel のどちらか一方が来るので、それぞれ 1 回きりの関数にする
    let on_change = {
        let input = input.clone();
        let shared = shared.clone();
        let ctx = ctx.clone();
        Closure::once_into_js(move || {
            let files: Vec<web_sys::File> = input
                .files()
                .map(|list| (0..list.length()).filter_map(|i| list.get(i)).collect())
                .unwrap_or_default();
            input.remove();
            if !files.is_empty() {
                wasm_bindgen_futures::spawn_local(upload_files(shared, ctx, files));
            }
        })
    };
    let on_cancel = {
        let input = input.clone();
        Closure::once_into_js(move || input.remove())
    };
    input
        .add_event_listener_with_callback("change", on_change.unchecked_ref())
        .map_err(|e| js_error(&e))?;
    input
        .add_event_listener_with_callback("cancel", on_cancel.unchecked_ref())
        .map_err(|e| js_error(&e))?;
    input.click();
    Ok(())
}

/// 選んだ PDF を 1 つずつ送る（サーバーと保存領域に負担をかけないよう、まとめては送らない）。
async fn upload_files(shared: SharedRef, ctx: egui::Context, files: Vec<web_sys::File>) {
    let total = files.len() as u32;
    let mut result = UploadResult {
        items: Vec::new(),
        errors: Vec::new(),
    };
    for (i, file) in files.iter().enumerate() {
        // 進み具合（何件目か）を一覧に出す
        with_list(|l| {
            l.busy = true;
            l.progress = (total > 1).then(|| (i as u32, total, file.name()));
        });
        ctx.request_repaint();
        match crate::api::upload_pdf(file).await {
            Ok(item) => result.items.push(item),
            Err(e) => result.errors.push((file.name(), e)),
        }
    }
    let message = upload_message(&result);
    with_list(|l| {
        l.busy = false;
        l.progress = None;
        l.stale = true;
        if message.is_some() {
            l.message = message;
        }
    });
    // 1 つだけアップロードしたらそのまま開く（まとめてなら一覧に残す）
    if result.items.len() == 1
        && result.errors.is_empty()
        && let Some(item) = result.items.pop()
    {
        crate::state::open_pdf(&shared, &ctx, item);
    }
    ctx.request_repaint();
}

fn refresh(ctx: &egui::Context) {
    with_list(|l| {
        l.loading = true;
        l.stale = false;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_pdfs().await;
        with_list(|l| {
            l.loading = false;
            match r {
                Ok(list) => l.list = Some(list),
                Err(e) => l.message = Some((false, e)),
            }
        });
        ctx.request_repaint();
    });
}

enum Action {
    Open(PdfItem),
    Rename(i64, String),
    Delete(i64),
    /// 全員に公開する
    Publish(PdfItem),
    /// 公開を取り消す（共有の番号）
    Unpublish(i64),
}

fn mb(bytes: i64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// 検索タブの「📄 PDF」。
pub fn list_ui(shared: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    if with_list(|l| l.stale && !l.loading) {
        refresh(&ctx);
    }
    let mut action = None;
    // 自分が全員に公開している PDF（共有キー → 共有の番号）
    if !shared.borrow().library.shares_loaded {
        crate::library_view::refresh_shares(shared, &ctx);
    }
    let published: std::collections::HashMap<String, i64> = shared
        .borrow()
        .library
        .shares
        .iter()
        .filter(|e| e.mine && e.listed && e.kind == paper_reader_shared::publish::PublishKind::Pdf)
        .map(|e| (e.ref_id.clone(), e.id))
        .collect();
    let (busy, progress) = with_list(|l| (l.busy, l.progress.clone()));
    ui.horizontal_wrapped(|ui| {
        if theme::primary_button(ui, "＋ PDF をアップロード", !busy)
            .on_hover_text("複数の PDF をまとめて選べます")
            .clicked()
        {
            upload(shared, &ctx);
        }
        if busy {
            ui.spinner();
            let text = match &progress {
                Some((done, total, name)) => {
                    format!("アップロード中… {} / {}（{name}）", done + 1, total)
                }
                None => "アップロード中…".to_string(),
            };
            ui.label(RichText::new(text).color(p.weak));
        }
    });
    with_list(|l| {
        if let Some(list) = &l.list {
            ui.label(
                RichText::new(format!(
                    "1 つ {} まで・保存領域 {} / {}（全員の合計）。アップロードした PDF は自分だけが見られます（「👥 全員に公開」したものを除く）",
                    mb(list.file_max_bytes),
                    mb(list.used_bytes),
                    mb(list.store_max_bytes)
                ))
                .small()
                .color(p.weak),
            );
            // 上限に近いときは、何が起きるかを文言で知らせる（自動では消さない）
            if list.store_max_bytes > 0 && list.used_bytes * 10 >= list.store_max_bytes * 8 {
                ui.label(
                    RichText::new(
                        "⚠ 保存領域が 8 割を超えました。いっぱいになると新しい PDF を保存できません（保存済みの PDF は自動では消しません）。管理者に PDF_STORE_MAX_MB を増やしてもらうか、要らない PDF を消してください",
                    )
                    .small()
                    .color(p.error),
                );
            }
        }
        if let Some((ok, m)) = &l.message {
            ui.label(RichText::new(m).color(if *ok { p.ok } else { p.error }));
        }
        ui.add_space(6.0);
        let items = l.list.as_ref().map(|x| x.items.clone()).unwrap_or_default();
        if items.is_empty() {
            if l.loading {
                ui.spinner();
            } else if l.list.is_some() {
                ui.label(
                    RichText::new(
                        "まだ PDF はありません。アップロードすると、本文の語や文を選んで辞書・解説を使えます",
                    )
                    .color(p.weak),
                );
            }
            return;
        }
        for item in items {
            theme::card(ui, |ui| {
                if let Some((id, title)) = l.renaming.as_mut().filter(|(id, _)| *id == item.id) {
                    let id = *id;
                    let mut cancel = false;
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(title).desired_width(220.0));
                        if ui.button("保存").clicked() {
                            action = Some(Action::Rename(id, title.clone()));
                        }
                        cancel = ui.button("やめる").clicked();
                    });
                    if cancel {
                        l.renaming = None;
                    }
                } else if ui
                    .add(
                        egui::Label::new(RichText::new(&item.title).strong().color(p.strong))
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("開く")
                    .clicked()
                {
                    action = Some(Action::Open(item.clone()));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}・{}", item.filename, mb(item.size)))
                            .small()
                            .color(p.weak),
                    );
                    if ui.small_button("開く").clicked() {
                        action = Some(Action::Open(item.clone()));
                    }
                    if ui.small_button("題名を変える").clicked() {
                        l.renaming = Some((item.id, item.title.clone()));
                    }
                    match published.get(item.share_key.as_str()) {
                        Some(&share_id) => {
                            theme::chip(ui, "👥 全員に公開中", p.ok, p.ok.gamma_multiply(0.15))
                                .on_hover_text("論文ライブラリの「共有された論文」に並んでいます");
                            if ui
                                .small_button("公開を取り消す")
                                .on_hover_text(
                                    "一覧から外し、新しく開けないようにします（すでに開いた人の手元の PDF は消えません）",
                                )
                                .clicked()
                            {
                                action = Some(Action::Unpublish(share_id));
                            }
                        }
                        None => {
                            if ui
                                .small_button("👥 全員に公開")
                                .on_hover_text(
                                    "このサーバーの利用者の「共有された論文」に、あなたの名前で並べます。あとで取り消せます",
                                )
                                .clicked()
                            {
                                action = Some(Action::Publish(item.clone()));
                            }
                        }
                    }
                    if l.confirm_delete == Some(item.id) {
                        if ui
                            .small_button(RichText::new("本当に消す").color(p.error))
                            .clicked()
                        {
                            action = Some(Action::Delete(item.id));
                            l.confirm_delete = None;
                        }
                        if ui.small_button("やめる").clicked() {
                            l.confirm_delete = None;
                        }
                    } else if ui.small_button("削除").clicked() {
                        l.confirm_delete = Some(item.id);
                    }
                });
            });
            ui.add_space(4.0);
        }
    });
    match action {
        None => {}
        Some(Action::Open(item)) => crate::state::open_pdf(shared, &ctx, item),
        Some(Action::Rename(id, title)) => {
            with_list(|l| l.renaming = None);
            spawn_update(&ctx, async move {
                crate::api::rename_pdf(id, &title).await.map(|_| ())
            });
        }
        Some(Action::Delete(id)) => {
            spawn_update(&ctx, async move { crate::api::delete_pdf(id).await });
            // 消した PDF の公開はサーバーが取り消すので、共有の一覧も読み直す
            shared.borrow_mut().library.shares_loaded = false;
        }
        Some(Action::Publish(item)) => crate::library_view::publish(
            shared,
            &ctx,
            paper_reader_shared::publish::SharePut {
                kind: paper_reader_shared::publish::PublishKind::Pdf,
                ref_id: item.share_key,
                title: item.title,
                authors: vec![],
                note: String::new(),
                listed: true,
            },
        ),
        Some(Action::Unpublish(id)) => crate::library_view::unpublish(shared, &ctx, id),
    }
}

fn spawn_update(
    ctx: &egui::Context,
    fut: impl std::future::Future<Output = Result<(), String>> + 'static,
) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = fut.await;
        with_list(|l| {
            l.message = r.err().map(|e| (false, e));
            l.stale = true;
        });
        ctx.request_repaint();
    });
}
