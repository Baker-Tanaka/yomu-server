//! スマホの「読む」表示: 本文の列を割り出し、余白を除いて画面の幅に並べる（docs/pdf-reading-design.md）。
//!
//! - 開いたら Worker に少しずつページを測ってもらい、列が決まったら（まだ触っていなければ）読む表示にする
//! - 列が決まらない PDF（スライド・スキャン）は紙面のまま
//! - 表示の種類・列・利用者が決めた幅は、PDF ごとにこの端末に覚える
//!
//! 計算は shared の pdf_column.rs・pdf_layout.rs。ここは状態と座標の当てはめだけを持つ。

use eframe::egui::{Pos2, Rect, Vec2};
use paper_reader_shared::pdf_column::{Column, PageMeasure, decide, lefts_on, sample_pages};
use paper_reader_shared::pdf_layout::{Anchor, Layout, Outside, Slice, outside};
use paper_reader_shared::pdf_render::{ImageBox, PageSize, WorkerRequest};
use serde::{Deserialize, Serialize};

use crate::pdf_state::{View, load_setting, save_setting};

/// 最初に測るページの数と、1 回に頼む数（描画の要求を待たせないよう小さく分ける）
const SAMPLE: usize = 48;
const BATCH: usize = 8;
/// 「読む」を既定にする画面の短い辺の上限（px。スマホを横にしても変わらないように短い辺で見る）
const PHONE_SIDE: f64 = 600.0;
/// 拡大の上限（点あたりの px）。横向きや iPad で文字が大きくなりすぎないように
const MAX_SCALE: f32 = 2.6;
/// 縦のスクロールバーの分（マウスの画面で、幅に合わせるときに引く）
const SCROLLBAR: f32 = 12.0;
/// 覚えておく PDF の数
const MAX_SAVED: usize = 50;
const SAVE_PREFIX: &str = "pdf-view:";
const SAVE_INDEX: &str = "pdf-view-index";
const SAVE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    /// 本文の列だけを並べる
    Read,
    /// ページをそのまま並べる
    Paper,
}

/// PDF ごとに端末に覚えること。
#[derive(Serialize, Deserialize)]
struct Saved {
    v: u32,
    /// 利用者が選んだ表示（選んでいなければ None）
    mode: Option<Mode>,
    column: Option<Column>,
}

pub(crate) struct Reader {
    key: String,
    mode: Mode,
    /// 利用者が選んだ表示
    chosen: Option<Mode>,
    /// 今の列（利用者が決めたもの、無ければ割り出したもの）と、割り出した列
    column: Option<Column>,
    found: Option<Column>,
    layout: Option<Layout>,
    measures: Vec<Option<PageMeasure>>,
    /// これから測るページ（先頭から）と、頼んでいる要求
    queue: Vec<u32>,
    pending: Option<u64>,
    started: bool,
    /// 最初に測るページのうち、まだのもの
    sample_left: usize,
}

impl Reader {
    pub(crate) fn new(key: &str, pages: &[PageSize]) -> Self {
        let saved = load(key);
        let column = saved.as_ref().and_then(|s| s.column.clone());
        let chosen = saved.and_then(|s| s.mode);
        let measures = vec![None; pages.len()];
        let layout = column
            .as_ref()
            .map(|c| Layout::reading(pages, c, &measures));
        let mode = if layout.is_some() && is_phone() && chosen != Some(Mode::Paper) {
            Mode::Read
        } else {
            Mode::Paper
        };
        Self {
            key: key.to_string(),
            mode,
            chosen,
            found: column.clone().filter(|c| !c.fixed),
            column,
            layout,
            measures,
            queue: Vec::new(),
            pending: None,
            started: false,
            sample_left: 0,
        }
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.mode == Mode::Read && self.layout.is_some()
    }

    /// 列を決めるための最初の測定が終わっていないか。
    pub(crate) fn is_sampling(&self) -> bool {
        crate::touch_select::is_touch_device() && (!self.started || self.sample_left > 0)
    }

    /// 読む表示にできるか（列が決まっている）。
    pub(crate) fn is_ready(&self) -> bool {
        self.layout.is_some()
    }

    pub(crate) fn has_fixed_width(&self) -> bool {
        self.column.as_ref().is_some_and(|c| c.fixed)
    }

    pub(crate) fn layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }

    pub(crate) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// 利用者が表示を選んだ（次に開いたときも同じにする）。
    pub(crate) fn choose(&mut self, mode: Mode) {
        self.chosen = Some(mode);
        self.save();
    }

    /// 1 段組の列（左端, 幅）。2 段組・決まっていないときは None。
    fn single(&self, page: usize) -> Option<(f32, f32)> {
        let c = self.column.as_ref().filter(|c| c.columns() == 1)?;
        let m = self.measures.get(page).and_then(Option::as_ref);
        Some((*lefts_on(c, page, m).first()?, c.width))
    }

    /// ページの、列の外にあるもの（ページ全体を見せているときは無い）。
    pub(crate) fn outside(&self, slice: &Slice) -> Vec<Outside> {
        // 利用者が決めた幅の外は、分かって切っているので印を出さない
        if slice.k < 1.0 || self.has_fixed_width() {
            return Vec::new();
        }
        let m = self.measures.get(slice.page).and_then(Option::as_ref);
        match (m, self.single(slice.page)) {
            (Some(m), Some((left, width))) => outside(m, left, width),
            _ => Vec::new(),
        }
    }

    /// 横にのぞけるか（隣の段を見せても意味がないので、1 段組だけ）。
    pub(crate) fn can_peek(&self) -> bool {
        self.column.as_ref().is_some_and(|c| c.columns() == 1)
    }

    fn save(&self) {
        if self.key.is_empty() {
            return;
        }
        let saved = Saved {
            v: SAVE_VERSION,
            mode: self.chosen,
            column: self.column.clone(),
        };
        if let Ok(json) = serde_json::to_string(&saved) {
            save_setting(&format!("{SAVE_PREFIX}{}", self.key), &json);
            remember(&self.key);
        }
    }
}

fn load(key: &str) -> Option<Saved> {
    let json = load_setting(&format!("{SAVE_PREFIX}{key}"))?;
    let saved: Saved = serde_json::from_str(&json).ok()?;
    let usable = saved.v == SAVE_VERSION && saved.column.as_ref().is_none_or(Column::is_valid);
    usable.then_some(saved)
}

/// 新しいものから一定の数だけ残し、古い PDF の分を消す。
fn remember(key: &str) {
    let old: Vec<String> = load_setting(SAVE_INDEX)
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    let mut keys = vec![key.to_string()];
    keys.extend(old.into_iter().filter(|k| k != key));
    for gone in keys.iter().skip(MAX_SAVED) {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.remove_item(&format!("{SAVE_PREFIX}{gone}"));
        }
    }
    keys.truncate(MAX_SAVED);
    if let Ok(json) = serde_json::to_string(&keys) {
        save_setting(SAVE_INDEX, &json);
    }
}

/// 指で操作する小さな画面か（iPad・PC は紙面を既定にする）。
pub(crate) fn is_phone() -> bool {
    let side = |v: Result<wasm_bindgen::JsValue, _>| v.ok().and_then(|v| v.as_f64());
    crate::touch_select::is_touch_device()
        && web_sys::window().is_some_and(|w| {
            let (a, b) = (side(w.inner_width()), side(w.inner_height()));
            // キーボードで縮んだ高さではなく、画面そのものの短い辺で見る
            let screen = w
                .screen()
                .ok()
                .and_then(|s| Some(s.width().ok()?.min(s.height().ok()?)));
            screen.map_or_else(
                || a.zip(b).is_some_and(|(a, b)| a.min(b) < PHONE_SIDE),
                |s| f64::from(s) < PHONE_SIDE,
            )
        })
}

// ───────────── 測る ─────────────

/// 測るページを Worker に頼む（1 回に少しずつ。最初の絵が出てから始める）。毎フレーム呼ぶ。
pub(crate) fn request_measures(view: &mut View) {
    if !crate::touch_select::is_touch_device() {
        return;
    }
    let total = view.pages.len();
    let r = &mut view.reading_view;
    if !r.started {
        r.started = true;
        let current = view.current_page as usize;
        r.queue = sample_pages(total, current, SAMPLE);
        r.sample_left = r.queue.len();
        // 残りは今のページに近い方から
        let mut rest: Vec<u32> = (1..=total as u32)
            .filter(|p| !r.queue.contains(p))
            .collect();
        rest.sort_by_key(|p| (*p as usize).abs_diff(current));
        r.queue.extend(rest);
    }
    if r.pending.is_some() || r.queue.is_empty() || view.tex.iter().all(Option::is_none) {
        return;
    }
    let n = BATCH.min(view.reading_view.queue.len());
    let pages: Vec<u32> = view.reading_view.queue.drain(..n).collect();
    let req = view.take_req();
    view.reading_view.pending = Some(req);
    crate::pdf_engine::send(
        &WorkerRequest::Measure {
            doc: view.doc,
            pages,
            req,
        },
        None,
    );
}

/// Worker がページを測った。
pub(crate) fn on_measured(view: &mut View, req: u64, pages: Vec<PageMeasure>) {
    let r = &mut view.reading_view;
    if r.pending != Some(req) {
        return;
    }
    r.pending = None;
    let sampling = r.sample_left > 0;
    r.sample_left = r.sample_left.saturating_sub(BATCH);
    for m in pages {
        let i = m.page as usize - 1;
        if let Some(slot) = r.measures.get_mut(i) {
            *slot = Some(m);
        }
    }
    if r.column.is_some() {
        rebuild(view);
    } else if sampling && r.sample_left == 0 {
        find_column(view);
    }
}

/// 測ったページから列を決め、まだ触っていなければ読む表示にする。
fn find_column(view: &mut View) {
    let r = &mut view.reading_view;
    let seen: Vec<PageMeasure> = r.measures.iter().flatten().cloned().collect();
    let Some(column) = decide(&seen, &view.pages, view.pages.len()) else {
        // 決まらなければ残りは測らない（余白の印にも使わない）
        r.queue.clear();
        return;
    };
    r.found = Some(column.clone());
    r.column = Some(column);
    r.layout = r
        .column
        .as_ref()
        .map(|c| Layout::reading(&view.pages, c, &r.measures));
    r.save();
    let start = is_phone() && r.chosen != Some(Mode::Paper) && !view.touch.moved;
    if start {
        show_reading(view);
    }
}

/// 測ったページを並べ方に反映する。見ている所は動かさない。
fn rebuild(view: &mut View) {
    let r = &mut view.reading_view;
    let Some(column) = &r.column else {
        return;
    };
    let new = Layout::reading(&view.pages, column, &r.measures);
    let old = r.layout.replace(new);
    let (Some(old), Some(new)) = (old, r.layout.as_ref()) else {
        return;
    };
    if r.mode != Mode::Read || view.last_scale <= 0.0 {
        return;
    }
    let y = view.last_offset.y / view.last_scale;
    let shift = old
        .to_page(0.0, y)
        .and_then(|a| Some(new.to_content(a)?.1 - old.to_content(a)?.1))
        .unwrap_or(0.0);
    if shift != 0.0 {
        view.last_offset.y = (view.last_offset.y + shift * view.last_scale).max(0.0);
        let offset = view.last_offset;
        view.jump(offset);
    }
}

// ───────────── 座標 ─────────────

/// 並べたものの、画面への当てはめ方。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Geo {
    /// 並べた単位あたりの px
    pub scale: f32,
    /// 左端の位置（px）
    pub left: f32,
    /// 中身の大きさ（px）
    pub content: Vec2,
}

impl Geo {
    /// 中身の左上が `origin`（画面の座標）のときの、切り片のページ全体の枠。
    pub(crate) fn page_rect(&self, origin: Pos2, s: &Slice, size: PageSize) -> Rect {
        let min = origin
            + Vec2::new(
                self.left + s.x * self.scale,
                (s.top - s.clip.y0 * s.k) * self.scale,
            );
        Rect::from_min_size(min, Vec2::new(size.width, size.height) * s.k * self.scale)
    }

    /// 切り片の見せる範囲。
    pub(crate) fn clip_rect(&self, origin: Pos2, s: &Slice) -> Rect {
        let x = |x: f32| origin.x + self.left + (s.x + x * s.k) * self.scale;
        Rect::from_min_max(
            Pos2::new(x(s.clip.x0), origin.y + s.top * self.scale),
            Pos2::new(x(s.clip.x1), origin.y + s.bottom() * self.scale),
        )
    }
}

/// 紙面を幅に合わせた倍率。横にしたスマホのスライドは、1 枚が画面に収まる大きさにする。
pub(crate) fn paper_fit(view: &View, avail: Vec2) -> f32 {
    let touch = crate::touch_select::is_touch_device();
    let bar = if touch { 0.0 } else { SCROLLBAR };
    let by_width = (avail.x - bar) / view.paper.width.max(1.0);
    if is_slideshow(view) {
        let tallest = view.pages.iter().map(|p| p.height).fold(1.0, f32::max);
        return by_width.min(avail.y / tallest).max(0.05);
    }
    by_width.max(0.05)
}

fn is_landscape() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(orientation: landscape)").ok().flatten())
        .is_some_and(|m| m.matches())
}

/// 横にしたスマホでスライドを見ているか（1 枚ずつめくる）。
pub(crate) fn is_slideshow(view: &View) -> bool {
    is_landscape()
        && !view.reading_view.is_ready()
        && is_phone()
        && view.pages.iter().all(|p| p.width > p.height)
}

pub(crate) fn reading_scale(layout: &Layout, avail: Vec2) -> f32 {
    (avail.x / layout.width.max(1.0)).min(MAX_SCALE)
}

/// 紙面を倍率 `scale` で見せるときの当てはめ方。
pub(crate) fn paper_geo(view: &View, avail: Vec2, scale: f32) -> Geo {
    let width = view.paper.width * scale;
    let content_w = avail.x.max(width);
    Geo {
        scale,
        left: (content_w - width) / 2.0,
        content: Vec2::new(content_w, view.paper.height * scale),
    }
}

/// 今の表示の当てはめ方。
pub(crate) fn geo(view: &View, avail: Vec2) -> Geo {
    match view.reading_view.layout() {
        Some(l) if view.reading_view.is_reading() => {
            let scale = reading_scale(l, avail);
            Geo {
                scale,
                left: (avail.x - l.width * scale) / 2.0 + view.touch.peek,
                content: Vec2::new(avail.x, l.height * scale),
            }
        }
        _ => paper_geo(view, avail, paper_fit(view, avail) * view.zoom),
    }
}

impl View {
    /// 今の並べ方。
    pub(crate) fn layout(&self) -> &Layout {
        match self.reading_view.layout() {
            Some(l) if self.reading_view.is_reading() => l,
            _ => &self.paper,
        }
    }
}

/// 表示の中の点（左上から。px）にあるページの位置。
pub(crate) fn anchor_at(view: &View, g: Geo, offset: Vec2, at: Vec2) -> Option<Anchor> {
    view.layout().to_page(
        (offset.x + at.x - g.left) / g.scale,
        (offset.y + at.y) / g.scale,
    )
}

// ───────────── 切り替え ─────────────

/// 切り替えた先の紙面・読む表示の、倍率とスクロールの位置。
pub(crate) struct Landing {
    pub zoom: f32,
    pub offset: Vec2,
}

/// `at`（表示の中の px）の下を動かさずに、読む表示から紙面に替える（見た目の大きさも同じまま）。
pub(crate) fn to_paper(view: &mut View, avail: Vec2, at: Vec2) -> Option<Landing> {
    let g = geo(view, avail);
    let a = anchor_at(view, g, view.last_offset, at)?;
    let k = view
        .layout()
        .slice_at((view.last_offset.y + at.y) / g.scale)?
        .k;
    let fit = paper_fit(view, avail);
    let scale = (g.scale * k).max(fit);
    let (x, y) = view.paper.to_content(a)?;
    let p = paper_geo(view, avail, scale);
    let offset = Vec2::new(p.left + x * scale, y * scale) - at;
    view.reading_view.set_mode(Mode::Paper);
    view.touch.reset_peek();
    Some(Landing {
        zoom: scale / fit,
        offset: clamp(offset, p.content, avail),
    })
}

/// 紙面の `at` の下にある段を、読む表示と同じ見た目にする紙面の倍率と位置。そのあと読む表示にしたときの位置も返す。
pub(crate) fn toward_reading(view: &View, avail: Vec2, at: Vec2) -> Option<(Landing, Vec2)> {
    let layout = view.reading_view.layout()?;
    let a = anchor_at(view, geo(view, avail), view.last_offset, at)?;
    let slice = layout.slice_of(a)?;
    // 切り片の中の点にしておく（このあとの計算で、隣の段が選ばれないように）
    let a = Anchor {
        x: a.x.clamp(slice.clip.x0, slice.clip.x1),
        y: a.y.clamp(slice.clip.y0, slice.clip.y1),
        ..a
    };
    let s = reading_scale(layout, avail);
    let (rx, ry) = layout.to_content(a)?;
    let left = (avail.x - layout.width * s) / 2.0;
    let read = clamp(
        Vec2::new(0.0, ry * s - at.y),
        Vec2::new(avail.x, layout.height * s),
        avail,
    );
    let screen = Vec2::new(left + rx * s, ry * s - read.y);
    let scale = slice.k * s;
    let (x, y) = view.paper.to_content(a)?;
    let p = paper_geo(view, avail, scale);
    let offset = Vec2::new(p.left + x * scale, y * scale) - screen;
    Some((
        Landing {
            zoom: scale / paper_fit(view, avail),
            offset: offset.max(Vec2::ZERO),
        },
        read,
    ))
}

pub(crate) fn clamp(offset: Vec2, content: Vec2, avail: Vec2) -> Vec2 {
    offset.min(content - avail).max(Vec2::ZERO)
}

/// 動きを付けずに、今の上端の所を読む表示にする。
fn show_reading(view: &mut View) {
    let landing = (view.last_scale > 0.0)
        .then(|| toward_reading(view, view.last_avail, Vec2::ZERO))
        .flatten();
    view.reading_view.set_mode(Mode::Read);
    if let Some((_, read)) = landing {
        view.last_offset = read;
        view.jump(read);
    }
}

/// 紙面で見えている幅を、この PDF の列にする（「この幅で読む」）。
pub(crate) fn fix_width(view: &mut View) {
    let avail = view.last_avail;
    let g = geo(view, avail);
    let center = avail / 2.0;
    let edges =
        [0.0, avail.x].map(|x| anchor_at(view, g, view.last_offset, Vec2::new(x, center.y)));
    let [Some(a), Some(b)] = edges else {
        return;
    };
    let pad = paper_reader_shared::pdf_layout::COLUMN_PAD;
    let size = view.pages[a.page];
    let (x0, x1) = (a.x.max(0.0) + pad, b.x.min(size.width) - pad);
    let r = &mut view.reading_view;
    let column = Column::fixed(a.page, x0, x1 - x0, r.found.as_ref());
    if !column.is_valid() {
        return;
    }
    r.layout = Some(Layout::reading(&view.pages, &column, &r.measures));
    r.column = Some(column);
    r.choose(Mode::Read);
    show_reading(view);
}

/// 決めた幅をやめ、割り出した列に戻す（決まっていなければ紙面だけにする）。
pub(crate) fn unfix_width(view: &mut View) {
    let r = &mut view.reading_view;
    r.column = r.found.clone();
    r.layout = r
        .column
        .as_ref()
        .map(|c| Layout::reading(&view.pages, c, &r.measures));
    if r.column.is_none() {
        // 前に決めた幅で開いて、まだ割り出していなかった
        r.started = false;
        r.measures.iter_mut().for_each(|m| *m = None);
    }
    r.save();
}

/// 図の枠などを、画面の座標の枠にする。
pub(crate) fn to_screen(
    view: &View,
    g: Geo,
    origin: Pos2,
    page: usize,
    b: ImageBox,
) -> Option<Rect> {
    let s = view.layout().slice_of(Anchor {
        page,
        x: (b.x0 + b.x1) / 2.0,
        y: (b.y0 + b.y1) / 2.0,
    })?;
    let r = g.page_rect(origin, s, *view.pages.get(page)?);
    let k = s.k * g.scale;
    Some(Rect::from_min_max(
        r.min + Vec2::new(b.x0, b.y0) * k,
        r.min + Vec2::new(b.x1, b.y1) * k,
    ))
}
