//! 左ペインの PDF ビューア。PDF.js の代わりに、描画と文字の取り出しは Rust（hayro）の Worker（pdf_engine.rs）、
//! 表示と操作は 2 つ目の eframe（egui）で行う。キャンバス（#pdf_canvas）は PDF を初めて開くときに作る。
//!
//! - ページは見えている所から Worker に描かせ、egui のテクスチャにして並べる。離れたページの絵は捨てる
//! - 画面の倍率どおりの解像度で描き（1 ページの画素数は上限まで）、拡大率を変えたら止まってから描き直す
//!   （それまでは今の絵を引き伸ばして見せる）
//! - 拡大縮小: Ctrl（⌘）＋ホイール・トラックパッドのピンチ・2 本指のピンチ（ポインタの位置を中心に）、
//!   道具の行の − ＋ と %（幅に合わせる）、Ctrl（⌘）＋ ＋／−／0
//! - 選択: マウスはドラッグで範囲、ダブルクリックで語。指は長押しで語を選び、そのままドラッグで広げる。
//!   選んだら解説ペインに渡し（`Hooks::on_select`）、選択の近くに「解説する・コピー」を出す
//! - スマホ: 本文の列だけを画面の幅に合わせた「読む」表示（pdf_reading.rs）と紙面を、ダブルタップで行き来する。
//!   指の動きは pdf_touch.rs。列の決まらない PDF（スライドなど）のダブルタップは pdf_guide.rs
//! - 状態は pdf_state.rs、表示の部分は pdf_ui.rs、文字の選択は pdf_select.rs

use std::cell::RefCell;

use eframe::egui;
use paper_reader_shared::pdf_bookmark::PdfSpot;
use paper_reader_shared::pdf_render::{ImageBox, TextGlyph};
use wasm_bindgen::JsCast;

use crate::dom::{SelectionInfo, Shortcut};
pub(crate) use crate::pdf_state::*;

pub(crate) const CANVAS_ID: &str = "pdf_canvas";
/// PDF を表示しているあいだ body に付ける（#paper を隠し、#pdf_canvas を出す。paper.css）
const OPEN_CLASS: &str = "pdf-open";
/// 解説ペイン（app.rs）に渡す口。
pub struct Hooks {
    /// 解説ペインの egui（配色を合わせる）
    pub main_ctx: egui::Context,
    pub on_select: Box<dyn Fn(SelectionInfo)>,
    pub on_shortcut: Box<dyn Fn(Shortcut)>,
}

thread_local! {
    pub(crate) static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static CTX: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
    static RUNNER: RefCell<Option<eframe::WebRunner>> = const { RefCell::new(None) };
    static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

pub fn set_hooks(hooks: Hooks) {
    HOOKS.with(|h| *h.borrow_mut() = Some(hooks));
}

fn repaint() {
    CTX.with(|c| {
        if let Some(ctx) = c.borrow().as_ref() {
            ctx.request_repaint();
        }
    });
}

fn set_visible(visible: bool) {
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let _ = body.class_list().toggle_with_force(OPEN_CLASS, visible);
    }
}

/// PDF のキャンバスと eframe を用意する（1 度だけ）。
async fn ensure_runner() -> Result<(), String> {
    if CTX.with(|c| c.borrow().is_some()) {
        return Ok(());
    }
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("document が取得できません")?;
    let canvas = match document.get_element_by_id(CANVAS_ID) {
        Some(c) => c,
        None => {
            let c = document
                .create_element("canvas")
                .map_err(|_| "PDF の表示を用意できません")?;
            c.set_id(CANVAS_ID);
            let _ = c.set_attribute("role", "application");
            let _ = c.set_attribute(
                "aria-label",
                "PDF の表示（語はダブルクリック・長押し、範囲はドラッグで選ぶ。指のダブルタップで本文の列と紙面を切り替え）",
            );
            let column = document
                .get_element_by_id("paper-column")
                .ok_or("#paper-column が見つかりません")?;
            column
                .append_child(&c)
                .map_err(|_| "PDF の表示を用意できません")?;
            c
        }
    }
    .dyn_into::<web_sys::HtmlCanvasElement>()
    .map_err(|_| "PDF の表示を用意できません")?;
    // 大きさを測れるよう、起動の前に出しておく
    set_visible(true);
    let runner = eframe::WebRunner::new();
    runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(|cc| {
                crate::app::install_fonts(&cc.egui_ctx);
                crate::theme::install(&cc.egui_ctx);
                // Ctrl＋ ＋／− は画面の文字の大きさではなく PDF の拡大に使う
                cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
                CTX.with(|c| *c.borrow_mut() = Some(cc.egui_ctx.clone()));
                crate::a11y::register(CANVAS_ID, &cc.egui_ctx, None);
                Ok(Box::new(PdfApp {
                    keyboard: crate::keyboard::Keyboard::new(&cc.egui_ctx, CANVAS_ID),
                }))
            }),
        )
        .await
        .map_err(|e| format!("PDF の表示を始められません（{e:?}）"))?;
    RUNNER.with(|r| *r.borrow_mut() = Some(runner));
    Ok(())
}

/// [`open`] の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// 左ペインに出した
    Shown,
    /// 待っている間にほかの論文・PDF を開いた（何も出していない）
    Superseded,
}

/// `url` の PDF を開いて左ペインに出す。`is_current` は、この要求がまだ最新か（論文と PDF で共通の番号）。
/// 追い越されていたら、途中の失敗も伝えずに [`Opened::Superseded`] を返す。
/// `key` は PDF の共有キー（表示の仕方をこの端末に覚える）。
pub async fn open(url: &str, key: &str, is_current: impl Fn() -> bool) -> Result<Opened, String> {
    close();
    let bytes = crate::api::fetch_pdf_bytes(url).await;
    if !is_current() {
        return Ok(Opened::Superseded);
    }
    let bytes = bytes?;
    let ready = ensure_runner().await;
    if !is_current() {
        hide_if_empty();
        return Ok(Opened::Superseded);
    }
    ready?;
    let opened = crate::pdf_engine::open(bytes).await;
    if !is_current() {
        if let Ok((doc, _)) = opened {
            crate::pdf_engine::close(doc);
        }
        hide_if_empty();
        return Ok(Opened::Superseded);
    }
    let (doc, pages) = opened?;
    VIEW.with(|v| *v.borrow_mut() = Some(View::new(doc, pages, key)));
    set_visible(true);
    repaint();
    Ok(Opened::Shown)
}

/// 出す PDF が無ければ、用意のために出したキャンバスを隠す（空のキャンバスで論文を覆わない）。
fn hide_if_empty() {
    if VIEW.with(|v| v.borrow().is_none()) {
        set_visible(false);
    }
}

/// 表示中の PDF を閉じる。
pub fn close() {
    let doc = VIEW.with(|v| v.borrow_mut().take().map(|view| view.doc));
    if let Some(doc) = doc {
        crate::pdf_engine::close(doc);
        crate::selection_menu::hide();
        crate::pdf_lens::close();
    }
    set_visible(false);
}

/// いちばん上に見えているページ（1 から）。PDF を表示していなければ None。
pub fn current_page() -> Option<u32> {
    VIEW.with(|v| v.borrow().as_ref().map(|view| view.current_page))
}

/// `page` ページ目（1 から）の頭まで移る。
pub fn scroll_to_page(page: u32) {
    VIEW.with(|v| {
        if let Some(view) = v.borrow_mut().as_mut() {
            view.scroll_to_page = Some(page.clamp(1, view.pages.len() as u32));
        }
    });
    repaint();
}

/// 全部のページの文字（`max` ページまで）。まだ取り出していなければ頼み、残りのページ数を Err で返す。
/// PDF を表示していなければ None。
pub fn all_text(max: u32) -> Option<Result<Vec<paper_reader_shared::passage::Passage>, usize>> {
    VIEW.with(|v| {
        let mut v = v.try_borrow_mut().ok()?;
        let view = v.as_mut()?;
        let n = view.pages.len().min(max as usize);
        (0..n).for_each(|i| view.ensure_text(i));
        let waiting = view.text[..n]
            .iter()
            .filter(|t| matches!(t, PageText::None | PageText::Pending(_)))
            .count();
        if waiting > 0 {
            return Some(Err(waiting));
        }
        // 文字を取り出せなかったページ（画像だけなど）は飛ばす
        Some(Ok((0..n)
            .filter_map(|i| {
                let g = view.glyphs(i)?;
                let text = paper_reader_shared::pdf_order::reading_text(g);
                (!text.is_empty()).then_some(paper_reader_shared::passage::Passage {
                    loc: i as u32 + 1,
                    text,
                })
            })
            .collect()))
    })
}

/// 選んでいる文字と、そのページ（1 から）。選んでいなければ None（#93）。
pub fn selected_quote() -> Option<(u32, String)> {
    VIEW.with(|v| {
        let v = v.try_borrow().ok()?;
        let view = v.as_ref()?;
        let sel = view.sel?;
        let glyphs = view.glyphs(sel.page)?;
        let text = paper_reader_shared::pdf_text::text_of(glyphs, sel.a, sel.b);
        (!text.is_empty()).then(|| (sel.page as u32 + 1, text))
    })
}

/// 共有リンクの引用（#93）: `page`（1 から）で `quote` を探して選び、そのページへ移る。
pub fn find_quote(page: u32, quote: String) {
    VIEW.with(|v| {
        if let Some(view) = v.borrow_mut().as_mut() {
            let page = page.clamp(1, view.pages.len() as u32);
            view.pending_quote = Some((page as usize - 1, quote));
            view.scroll_to_page = Some(page);
        }
    });
    repaint();
}

/// 付箋を貼る位置と書き出し（#112）: 選んでいる文字（`use_selection` のとき）の行、無ければ画面のいちばん上の位置。
/// PDF を表示していなければ None。
pub fn reading_spot(use_selection: bool) -> Option<(PdfSpot, String)> {
    VIEW.with(|v| {
        let v = v.try_borrow().ok()?;
        let view = v.as_ref()?;
        let selected = use_selection.then_some(view.sel).flatten().and_then(|sel| {
            let g = view.glyphs(sel.page)?.get(sel.a.min(sel.b))?;
            Some(PdfSpot {
                page: sel.page as u32 + 1,
                y: g.y0,
            })
        });
        let spot = selected.unwrap_or_else(|| {
            let i = view.current_page.clamp(1, view.pages.len().max(1) as u32) as usize - 1;
            let height = view.pages.get(i).map_or(0.0, |p| p.height);
            PdfSpot {
                page: i as u32 + 1,
                y: view.page_frac * height,
            }
        });
        let glyphs = view.glyphs(spot.page as usize - 1).unwrap_or(&[]);
        let snippet = paper_reader_shared::pdf_bookmark::snippet_at(glyphs, spot.page, spot.y);
        Some((spot, snippet))
    })
}

/// ページ数（PDF を表示していなければ 0）。
pub fn page_count() -> u32 {
    VIEW.with(|v| {
        v.borrow()
            .as_ref()
            .map_or(0, |view| view.pages.len() as u32)
    })
}

/// 付箋の印を出す（None で消す）。`scroll` ならその位置まで移る。
pub fn show_bookmark(spot: Option<PdfSpot>, scroll: bool) {
    VIEW.with(|v| {
        if let Ok(mut view) = v.try_borrow_mut()
            && let Some(view) = view.as_mut()
        {
            view.bookmark = spot;
            if scroll && let Some(spot) = spot {
                view.scroll_to_point = Some(Point {
                    page: spot.page,
                    x: None,
                    y: spot.y,
                });
            }
        }
    });
    repaint();
}

/// 選択を外す（解説ペインの Esc・別の選択など）。描画の途中に呼ばれても借りられなければ何もしない。
pub fn clear_selection() {
    VIEW.with(|v| {
        if let Ok(mut view) = v.try_borrow_mut()
            && let Some(view) = view.as_mut()
        {
            view.sel = None;
            view.committed = None;
            view.menu_open = false;
        }
    });
    repaint();
}

// ───────────── Worker から（pdf_engine.rs） ─────────────

pub fn on_rendered(doc: u32, page: u32, req: u64, width: u32, height: u32, pixels: Vec<u8>) {
    let Some(ctx) = CTX.with(|c| c.borrow().clone()) else {
        return;
    };
    // 段落の中の数式の絵
    if crate::pdf_lens::on_rendered(req, width, height, &pixels) {
        return;
    }
    // 拡大して見せる画像
    let zoom = VIEW.with(|v| {
        let mut v = v.borrow_mut();
        let view = v.as_mut().filter(|view| view.doc == doc)?;
        view.image_zoom
            .filter(|(r, _, _)| *r == req)
            .and_then(|_| view.image_zoom.take())
    });
    if let Some((_, i, b)) = zoom {
        let page_size = VIEW.with(|v| {
            v.borrow()
                .as_ref()
                .and_then(|view| view.pages.get(i).copied())
        });
        if let Some(size) = page_size {
            show_image_crop(&pixels, width, height, width as f32 / size.width, b);
        }
        return;
    }
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        let Some(view) = v.as_mut().filter(|view| view.doc == doc) else {
            return;
        };
        let Some(i) = (page as usize).checked_sub(1) else {
            return;
        };
        let Some(pending) = view.pending.get_mut(i).and_then(Option::take) else {
            return;
        };
        if pending.req != req {
            // もっと新しいものを頼んでいる（そちらを待つ）
            view.pending[i] = Some(pending);
            return;
        }
        if pixels.len() != width as usize * height as usize * 4 {
            view.failed[i] = Some((pending.scale, pending.dark));
            view.error = Some("描いた画像の大きさが合いません".into());
            return;
        }
        let image =
            egui::ColorImage::from_rgba_premultiplied([width as usize, height as usize], &pixels);
        let tex = ctx.load_texture(
            format!("pdf-{doc}-{page}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        view.tex[i] = Some(PageTex {
            tex,
            scale: pending.scale,
            dark: pending.dark,
        });
    });
    ctx.request_repaint();
}

pub fn on_text(doc: u32, page: u32, req: u64, glyphs: Vec<TextGlyph>, images: Vec<ImageBox>) {
    VIEW.with(|v| {
        if let Some(view) = v.borrow_mut().as_mut().filter(|view| view.doc == doc)
            && let Some(i) = (page as usize).checked_sub(1)
            && let Some(t) = view.text.get_mut(i)
            && matches!(t, PageText::Pending(r) if *r == req)
        {
            *t = PageText::Ready(glyphs);
            if let Some(slot) = view.images.get_mut(i) {
                *slot = images;
            }
        }
    });
    repaint();
}

/// Worker から目次と語数が届いた（#91）。
pub fn on_outline(
    doc: u32,
    req: u64,
    entries: Vec<paper_reader_shared::pdf_outline::OutlineEntry>,
    words: Vec<u32>,
) {
    VIEW.with(|v| {
        if let Some(view) = v.borrow_mut().as_mut().filter(|view| view.doc == doc) {
            view.reading.on_outline(req, entries, words);
        }
    });
    repaint();
}

/// Worker がページを測った（「読む」表示の列）。
pub fn on_measured(doc: u32, req: u64, pages: Vec<paper_reader_shared::pdf_column::PageMeasure>) {
    VIEW.with(|v| {
        if let Some(view) = v.borrow_mut().as_mut().filter(|view| view.doc == doc) {
            crate::pdf_reading::on_measured(view, req, pages);
        }
    });
    repaint();
}

/// 選んでいる語を含む段落を、下のシートに大きく出す。
pub fn show_paragraph() {
    VIEW.with(|v| {
        if let Ok(mut view) = v.try_borrow_mut()
            && let Some(view) = view.as_mut()
        {
            crate::pdf_lens::open(view);
        }
    });
    repaint();
}

/// 段落をそのまま解説ペインに渡して解説する。
pub(crate) fn explain(info: SelectionInfo) {
    HOOKS.with(|h| {
        if let Some(hooks) = h.borrow().as_ref() {
            (hooks.on_select)(info);
            (hooks.on_shortcut)(Shortcut::Explain);
        }
    });
}

pub fn on_error(doc: u32, req: u64, message: &str) {
    log::warn!("PDF の描画: {message}");
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        let Some(view) = v.as_mut().filter(|view| view.doc == doc) else {
            return;
        };
        for (p, f) in view.pending.iter_mut().zip(view.failed.iter_mut()) {
            if let Some(pending) = p.take_if(|p| p.req == req) {
                *f = Some((pending.scale, pending.dark));
                view.error = Some(message.to_string());
            }
        }
        for t in &mut view.text {
            if matches!(t, PageText::Pending(r) if *r == req) {
                *t = PageText::Failed;
            }
        }
        view.reading.on_failed(Some(req));
        if view.image_zoom.is_some_and(|(r, _, _)| r == req) {
            view.image_zoom = None;
            crate::image_viewer::show_message("図を描けませんでした");
        }
    });
    repaint();
}

/// Worker が止まった（読み込めない・落ちた）。待っている描画と文字を失敗にする（次に開くときは起動し直す）。
pub fn on_worker_dead() {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        let Some(view) = v.as_mut() else {
            return;
        };
        for (p, f) in view.pending.iter_mut().zip(view.failed.iter_mut()) {
            if let Some(pending) = p.take() {
                *f = Some((pending.scale, pending.dark));
            }
        }
        for t in &mut view.text {
            if matches!(t, PageText::Pending(_)) {
                *t = PageText::Failed;
            }
        }
        view.reading.on_failed(None);
        view.error = Some("PDF の描画が止まりました。開き直してください".into());
    });
    repaint();
}

/// 描いたページ（`scale` は点あたりの画素）の範囲 `b` を切り出して、canvas に描く。
pub(crate) fn crop_to_canvas(
    canvas: &web_sys::HtmlCanvasElement,
    pixels: &[u8],
    (width, height): (u32, u32),
    scale: f32,
    b: ImageBox,
) -> Result<(), wasm_bindgen::JsValue> {
    let (x, y, w, h) =
        paper_reader_shared::zoom::crop_pixels((b.x0, b.y0, b.x1, b.y1), scale, width, height)
            .filter(|_| pixels.len() >= width as usize * height as usize * 4)
            .ok_or(wasm_bindgen::JsValue::NULL)?;
    let mut crop = Vec::with_capacity((w * h * 4) as usize);
    for row in y..y + h {
        let start = ((row * width + x) * 4) as usize;
        crop.extend_from_slice(&pixels[start..start + (w * 4) as usize]);
    }
    canvas.set_width(w);
    canvas.set_height(h);
    let context: web_sys::CanvasRenderingContext2d = canvas
        .get_context("2d")?
        .ok_or(wasm_bindgen::JsValue::NULL)?
        .dyn_into()?;
    let image =
        web_sys::ImageData::new_with_u8_clamped_array_and_sh(wasm_bindgen::Clamped(&crop), w, h)?;
    context.put_image_data(&image, 0.0, 0.0)
}

/// 描いたページから画像の範囲を切り出し、拡大ビューアに出す（canvas）。
fn show_image_crop(pixels: &[u8], width: u32, height: u32, scale: f32, b: ImageBox) {
    if pixels.len() < width as usize * height as usize * 4 {
        crate::image_viewer::show_message("図を描けませんでした");
        return;
    }
    // 描いている間に閉じていたら出さない
    if !crate::image_viewer::is_open() {
        return;
    }
    let result = (|| -> Result<(), wasm_bindgen::JsValue> {
        let doc = web_sys::window()
            .and_then(|w| w.document())
            .ok_or(wasm_bindgen::JsValue::NULL)?;
        let canvas: web_sys::HtmlCanvasElement = doc.create_element("canvas")?.dyn_into()?;
        crop_to_canvas(&canvas, pixels, (width, height), scale, b)?;
        let (w, h) = (canvas.width(), canvas.height());
        // 表示の大きさは CSS の画素（画面の倍率で割る）
        let dpr = web_sys::window().map_or(1.0, |w| w.device_pixel_ratio()) as f32;
        crate::image_viewer::open_element(
            canvas.unchecked_into(),
            (w as f32 / dpr, h as f32 / dpr),
        );
        Ok(())
    })();
    if result.is_err() {
        log::warn!("PDF の画像を拡大できません");
    }
}

// ───────────── eframe ─────────────

struct PdfApp {
    keyboard: crate::keyboard::Keyboard,
}

impl eframe::App for PdfApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // 配色は解説ペインに合わせる
        let theme = HOOKS.with(|h| h.borrow().as_ref().map(|h| h.main_ctx.theme()));
        if let Some(theme) = theme
            && ui.ctx().theme() != theme
        {
            ui.ctx().set_theme(theme);
        }
        let mut events = Vec::new();
        self.keyboard.begin(ui);
        VIEW.with(|v| match v.borrow_mut().as_mut() {
            Some(view) => crate::pdf_ui::show(view, ui, &mut events),
            None => crate::pdf_ui::blank(ui),
        });
        self.keyboard.end(ui);
        // 解説ペインへは、VIEW を返してから渡す（向こうから clear_selection などが呼ばれても借りられるように）
        HOOKS.with(|h| {
            if let Some(hooks) = h.borrow().as_ref() {
                for e in events {
                    match e {
                        Event::Select(info) => (hooks.on_select)(info),
                        Event::Shortcut(s) => (hooks.on_shortcut)(s),
                    }
                }
            }
        });
    }
}
