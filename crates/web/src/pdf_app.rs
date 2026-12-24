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
//! - 指のダブルタップ: その段を画面の幅に拡大し、払うと読む順に進む（pdf_guide.rs）
//! - 表示の部分は pdf_ui.rs

use std::cell::RefCell;

use eframe::egui;
use paper_reader_shared::pdf_bookmark::PdfSpot;
use paper_reader_shared::pdf_render::{ImageBox, PageSize, TextGlyph, WorkerRequest, capped_scale};
use paper_reader_shared::zoom::{clamp_zoom, parse_saved_zoom};
use wasm_bindgen::JsCast;

use crate::dom::{SelectionInfo, Shortcut};

pub(crate) const CANVAS_ID: &str = "pdf_canvas";
/// PDF を表示しているあいだ body に付ける（#paper を隠し、#pdf_canvas を出す。paper.css）
const OPEN_CLASS: &str = "pdf-open";
const ZOOM_KEY: &str = "pdf-zoom";
const DARK_KEY: &str = "pdf-dark";
/// ページの周りの余白と、ページの間（点）
pub(crate) const PAD_PT: f32 = 16.0;
pub(crate) const GAP_PT: f32 = 14.0;
/// 決めたスクロールの位置を当て続けるフレーム数（最初のフレームは前の大きさで切り詰められるため）
const OFFSET_FRAMES: u8 = 2;
/// 拡大率を変えてから描き直すまで待つ時間（秒）
pub(crate) const RERENDER_DELAY: f64 = 0.15;
/// 同時に Worker に頼む描画の数（見えている所から順に）
pub(crate) const MAX_PENDING: usize = 3;
/// 描いてある絵の解像度と、欲しい解像度がこの割合以上ずれたら描き直す
pub(crate) const RESCALE: f32 = 0.12;
/// 画像を拡大して見せるときの、切り出す画像の幅の目安（画素）と倍率の範囲（点あたりの画素）
const IMAGE_ZOOM_PX: f32 = 2400.0;
const IMAGE_ZOOM_SCALE: (f32, f32) = (2.0, 8.0);

/// 解説ペイン（app.rs）に渡す口。
pub struct Hooks {
    /// 解説ペインの egui（配色を合わせる）
    pub main_ctx: egui::Context,
    pub on_select: Box<dyn Fn(SelectionInfo)>,
    pub on_shortcut: Box<dyn Fn(Shortcut)>,
}

/// ページの色: アプリの配色に合わせる・いつも暗く・いつも白
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dark {
    Auto,
    On,
    Off,
}

impl Dark {
    fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    fn parse(s: Option<&str>) -> Self {
        match s {
            Some("on") => Self::On,
            Some("off") => Self::Off,
            _ => Self::Auto,
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Auto => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub(crate) fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::On => (
                "\u{E330} 暗く",
                "ページの色: いつも暗くする（押すと「白」）",
            ),
            Self::Off => ("\u{E472} 白", "ページの色: いつも白（押すと「自動」）"),
            Self::Auto => (
                "\u{E18C} 自動",
                "ページの色: アプリの配色に合わせる（押すと「暗く」）",
            ),
        }
    }
}

pub(crate) struct PageTex {
    pub tex: egui::TextureHandle,
    /// 描いた解像度（点あたりの画素）
    pub scale: f32,
    pub dark: bool,
}

pub(crate) struct Pending {
    pub req: u64,
    pub scale: f32,
    pub dark: bool,
}

pub(crate) enum PageText {
    None,
    Pending(u64),
    Ready(Vec<TextGlyph>),
    Failed,
}

/// 選んでいる範囲（1 ページの中。文字の番号）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sel {
    pub page: usize,
    pub a: usize,
    pub b: usize,
}

/// 表示中の PDF。
pub(crate) struct View {
    pub doc: u32,
    pub pages: Vec<PageSize>,
    /// 各ページの上端（点。上の余白を含む）
    pub tops: Vec<f32>,
    /// 全体の高さ（点。下の余白を含む）
    pub total_h: f32,
    pub max_w: f32,
    pub tex: Vec<Option<PageTex>>,
    pub pending: Vec<Option<Pending>>,
    /// 描けなかったページ（その解像度・色で）。同じものを頼み直し続けない
    pub failed: Vec<Option<(f32, bool)>>,
    pub text: Vec<PageText>,
    /// ページの画像の枠（文字と一緒に届く。押すと拡大して見せる）
    pub images: Vec<Vec<ImageBox>>,
    /// 拡大して見せるために描いている画像（要求, ページ, 枠）
    pub image_zoom: Option<(u64, usize, ImageBox)>,
    /// 拡大率（1 = 幅に合わせる）
    pub zoom: f32,
    pub dark: Dark,
    /// 拡大率を最後に変えた時刻（秒）
    pub zoom_changed: f64,
    pub next_req: u64,
    pub sel: Option<Sel>,
    /// 解説ペインに渡した選択（同じものを何度も渡さない）
    pub committed: Option<Sel>,
    /// 読み上げ用に文字を出したページ（1 から。0 なら出していない）
    pub read_page: u32,
    /// 選択の近くにメニュー（HTML の本文と同じ #selection-menu）を出すか
    pub menu_open: bool,
    /// メニューを出したか（false なら次の描画で出し直す）と、そのとき寄せた選択の枠（画面の座標。画面の外なら None）
    pub menu_shown: bool,
    pub menu_rect: Option<egui::Rect>,
    /// 指で長押しして選んでいる途中（ドラッグでスクロールせず、範囲を広げる）
    pub touch_selecting: bool,
    /// 次の描画で移るページ（1 から）
    pub scroll_to_page: Option<u32>,
    /// 次の描画で使うスクロールの位置（拡大の中心を保つため）
    pub scroll_offset: Option<egui::Vec2>,
    /// scroll_offset を当て続ける残りのフレーム
    pub offset_frames: u8,
    /// 長押しした指の位置（動いたら範囲を広げ始める）
    pub touch_origin: Option<egui::Pos2>,
    /// いちばん上に見えているページ（1 から）
    pub current_page: u32,
    /// いちばん上に見えているページの、画面の上端より上に出た割合（0〜1。読んだ位置に使う）
    pub page_frac: f32,
    /// 次の描画で移る位置（ページは 1 から, ページの中の点。目次から）
    pub scroll_to_point: Option<(u32, f32)>,
    /// 目次と残りの読書時間（#91）
    pub reading: crate::pdf_toc::Reading,
    /// 共有リンクの引用（#93）: 文字が届いたら、このページ（0 から）でこの文字を探して選ぶ
    pub pending_quote: Option<(usize, String)>,
    /// 付箋（#112）の位置。ページの左に印を出す
    pub bookmark: Option<PdfSpot>,
    pub error: Option<String>,
    /// 前の描画の表示の範囲（画面の座標）・スクロールの位置・倍率（拡大の中心を求める）
    pub last_inner: egui::Rect,
    pub last_offset: egui::Vec2,
    pub last_scale: f32,
    pub last_avail_w: f32,
    /// ドラッグで選んでいるときの始まり（ページ, 文字）
    pub drag_anchor: Option<(usize, usize)>,
    /// ダブルタップの拡大（#114）で読んでいる位置と、次の描画でする操作、指の動き
    pub guide: Option<crate::pdf_guide::Guide>,
    pub guide_ask: Option<crate::pdf_guide::Ask>,
    pub guide_panels: crate::pdf_guide::PanelCache,
    pub finger: crate::pdf_guide::Finger,
    /// 指で押した画像（押した時刻, ページ, 枠）。ダブルタップでないと分かってから拡大して見せる
    pub image_tap: Option<(f64, usize, ImageBox)>,
}

impl View {
    fn new(doc: u32, pages: Vec<PageSize>) -> Self {
        let mut tops = Vec::with_capacity(pages.len());
        let mut y = PAD_PT;
        for p in &pages {
            tops.push(y);
            y += p.height + GAP_PT;
        }
        let total_h = y - GAP_PT + PAD_PT;
        let max_w = pages.iter().map(|p| p.width).fold(1.0, f32::max);
        let n = pages.len();
        Self {
            doc,
            tops,
            total_h,
            max_w,
            tex: (0..n).map(|_| None).collect(),
            pending: (0..n).map(|_| None).collect(),
            failed: (0..n).map(|_| None).collect(),
            text: (0..n).map(|_| PageText::None).collect(),
            images: (0..n).map(|_| Vec::new()).collect(),
            image_zoom: None,
            pages,
            zoom: parse_saved_zoom(load_setting(ZOOM_KEY).as_deref()).unwrap_or(1.0) as f32,
            dark: Dark::parse(load_setting(DARK_KEY).as_deref()),
            zoom_changed: 0.0,
            next_req: 1,
            sel: None,
            committed: None,
            read_page: 0,
            menu_open: false,
            menu_shown: false,
            menu_rect: None,
            touch_selecting: false,
            scroll_to_page: None,
            scroll_offset: None,
            offset_frames: 0,
            touch_origin: None,
            current_page: 1,
            page_frac: 0.0,
            scroll_to_point: None,
            reading: crate::pdf_toc::Reading::default(),
            pending_quote: None,
            bookmark: None,
            error: None,
            last_inner: egui::Rect::NOTHING,
            last_offset: egui::Vec2::ZERO,
            last_scale: 0.0,
            last_avail_w: 0.0,
            drag_anchor: None,
            guide: None,
            guide_ask: None,
            guide_panels: None,
            finger: crate::pdf_guide::Finger::default(),
            image_tap: None,
        }
    }

    /// 拡大率を変え、この端末に覚える。
    pub(crate) fn set_zoom(&mut self, zoom: f32, now: f64) {
        self.set_zoom_unsaved(zoom, now);
        save_setting(ZOOM_KEY, &self.zoom.to_string());
    }

    /// 拡大率を変える（覚えない。ダブルタップの拡大用）。
    pub(crate) fn set_zoom_unsaved(&mut self, zoom: f32, now: f64) {
        let zoom = clamp_zoom(f64::from(zoom)) as f32;
        if (zoom - self.zoom).abs() < 1e-6 {
            return;
        }
        self.zoom = zoom;
        self.zoom_changed = now;
    }

    /// 次の描画でスクロールする位置を決める。
    pub(crate) fn jump(&mut self, offset: egui::Vec2) {
        self.scroll_offset = Some(offset);
        self.offset_frames = OFFSET_FRAMES;
    }

    pub(crate) fn set_dark(&mut self, dark: Dark) {
        self.dark = dark;
        save_setting(DARK_KEY, dark.key());
    }

    pub(crate) fn take_req(&mut self) -> u64 {
        let req = self.next_req;
        self.next_req += 1;
        req
    }

    /// ページ `i` を、欲しい解像度で描くよう頼む（描いてある絵で足りていれば頼まない）。頼んだら true。
    pub(crate) fn ensure_render(&mut self, i: usize, want: f32, dark: bool, settled: bool) -> bool {
        let want = capped_scale(self.pages[i], want);
        let close = |scale: f32| (scale - want).abs() / want < RESCALE;
        if self.tex[i]
            .as_ref()
            .is_some_and(|t| t.dark == dark && close(t.scale))
        {
            return false;
        }
        if self.pending[i]
            .as_ref()
            .is_some_and(|p| p.dark == dark && close(p.scale))
        {
            return false;
        }
        if self.failed[i].is_some_and(|(scale, d)| d == dark && close(scale)) {
            return false;
        }
        // 拡大率を変えている途中は、絵の無いページだけ描く（あるものは引き伸ばして見せておく）
        if !settled && self.tex[i].is_some() {
            return false;
        }
        if self.pending.iter().filter(|p| p.is_some()).count() >= MAX_PENDING {
            return false;
        }
        let req = self.take_req();
        self.pending[i] = Some(Pending {
            req,
            scale: want,
            dark,
        });
        crate::pdf_engine::send(
            &WorkerRequest::Render {
                doc: self.doc,
                page: i as u32 + 1,
                scale: want,
                req,
                dark,
            },
            None,
        );
        true
    }

    /// ページ `i` の文字を、まだなら取り出すよう頼む。
    pub(crate) fn ensure_text(&mut self, i: usize) {
        if !matches!(self.text[i], PageText::None) {
            return;
        }
        let req = self.take_req();
        self.text[i] = PageText::Pending(req);
        crate::pdf_engine::send(
            &WorkerRequest::Text {
                doc: self.doc,
                page: i as u32 + 1,
                req,
            },
            None,
        );
    }

    /// ページ `i` の画像 `b` を、拡大して見せるために高い解像度で描くよう頼む（描けたら on_rendered でビューアに出す）。
    pub(crate) fn request_image_zoom(&mut self, i: usize, b: ImageBox) {
        let width = (b.x1 - b.x0).max(1.0);
        let scale = capped_scale(
            self.pages[i],
            (IMAGE_ZOOM_PX / width).clamp(IMAGE_ZOOM_SCALE.0, IMAGE_ZOOM_SCALE.1),
        );
        let req = self.take_req();
        self.image_zoom = Some((req, i, b));
        // すぐにビューアを開いて「描画中」を見せる（描けたら差し替える）
        crate::image_viewer::show_message("図を高い解像度で描いています…");
        crate::pdf_engine::send(
            &WorkerRequest::Render {
                doc: self.doc,
                page: i as u32 + 1,
                scale,
                req,
                // 図は元の色で見せる
                dark: false,
            },
            None,
        );
    }

    /// 見えている範囲から離れたページの絵を捨てる（GPU のメモリを抑える）。
    pub(crate) fn release_far(&mut self, keep: std::ops::Range<usize>) {
        for (i, t) in self.tex.iter_mut().enumerate() {
            if !keep.contains(&i) {
                *t = None;
            }
        }
    }

    pub(crate) fn glyphs(&self, page: usize) -> Option<&[TextGlyph]> {
        match self.text.get(page)? {
            PageText::Ready(g) => Some(g),
            _ => None,
        }
    }
}

/// 描画のあとに解説ペインへ渡すもの（VIEW を借りていないときに渡す）。
pub(crate) enum Event {
    Select(SelectionInfo),
    Shortcut(Shortcut),
}

thread_local! {
    pub(crate) static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static CTX: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
    static RUNNER: RefCell<Option<eframe::WebRunner>> = const { RefCell::new(None) };
    static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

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
                "PDF の表示（語はダブルクリック・長押し、範囲はドラッグで選ぶ。指のダブルタップで段に合わせて拡大）",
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
pub async fn open(url: &str, is_current: impl Fn() -> bool) -> Result<Opened, String> {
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
    VIEW.with(|v| *v.borrow_mut() = Some(View::new(doc, pages)));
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
                view.scroll_to_point = Some((spot.page, spot.y));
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
    let Some((x, y, w, h)) =
        paper_reader_shared::zoom::crop_pixels((b.x0, b.y0, b.x1, b.y1), scale, width, height)
    else {
        return;
    };
    let mut crop = Vec::with_capacity((w * h * 4) as usize);
    for row in y..y + h {
        let start = ((row * width + x) * 4) as usize;
        crop.extend_from_slice(&pixels[start..start + (w * 4) as usize]);
    }
    let result = (|| -> Result<(), wasm_bindgen::JsValue> {
        let doc = web_sys::window()
            .and_then(|w| w.document())
            .ok_or(wasm_bindgen::JsValue::NULL)?;
        let canvas: web_sys::HtmlCanvasElement = doc.create_element("canvas")?.dyn_into()?;
        canvas.set_width(w);
        canvas.set_height(h);
        let context: web_sys::CanvasRenderingContext2d = canvas
            .get_context("2d")?
            .ok_or(wasm_bindgen::JsValue::NULL)?
            .dyn_into()?;
        let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
            wasm_bindgen::Clamped(&crop),
            w,
            h,
        )?;
        context.put_image_data(&image, 0.0, 0.0)?;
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
