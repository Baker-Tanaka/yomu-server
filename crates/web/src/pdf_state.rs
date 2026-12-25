//! 表示中の PDF の状態（pdf_app.rs が持ち、pdf_ui.rs などが使う）。

use eframe::egui;
use paper_reader_shared::pdf_bookmark::PdfSpot;
use paper_reader_shared::pdf_layout::Layout;
use paper_reader_shared::pdf_render::{ImageBox, PageSize, TextGlyph, WorkerRequest, capped_scale};
use paper_reader_shared::zoom::{clamp_zoom, parse_saved_zoom};

use crate::dom::{SelectionInfo, Shortcut};

const ZOOM_KEY: &str = "pdf-zoom";
const DARK_KEY: &str = "pdf-dark";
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

/// 移る先（ページは 1 から。`x` が分からなければ最初の段）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub page: u32,
    pub x: Option<f32>,
    pub y: f32,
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
    /// 紙面（ページをそのまま並べる）
    pub paper: Layout,
    /// 「読む」表示（スマホ。本文の列だけを並べる）
    pub reading_view: crate::pdf_reading::Reader,
    /// 指の動きと、表示を切り替える動き
    pub touch: crate::pdf_touch::Touch,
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
    /// 次の描画で移る位置（目次・付箋から）
    pub scroll_to_point: Option<Point>,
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
    pub last_avail: egui::Vec2,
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
    pub(crate) fn new(doc: u32, pages: Vec<PageSize>, key: &str) -> Self {
        let n = pages.len();
        Self {
            doc,
            paper: Layout::paper(&pages),
            reading_view: crate::pdf_reading::Reader::new(key, &pages),
            touch: crate::pdf_touch::Touch::default(),
            tex: (0..n).map(|_| None).collect(),
            pending: (0..n).map(|_| None).collect(),
            failed: (0..n).map(|_| None).collect(),
            text: (0..n).map(|_| PageText::None).collect(),
            images: (0..n).map(|_| Vec::new()).collect(),
            image_zoom: None,
            pages,
            // 指の画面では、いつも幅に合わせて始める（読みやすい大きさは「読む」表示が決める）
            zoom: if crate::touch_select::is_touch_device() {
                1.0
            } else {
                parse_saved_zoom(load_setting(ZOOM_KEY).as_deref()).unwrap_or(1.0) as f32
            },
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
            last_avail: egui::Vec2::ZERO,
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
        if !crate::touch_select::is_touch_device() {
            save_setting(ZOOM_KEY, &self.zoom.to_string());
        }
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

pub(crate) fn load_setting(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

pub(crate) fn save_setting(key: &str, value: &str) {
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(key, value);
    }
}
