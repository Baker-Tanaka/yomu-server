//! PDF ビューア（pdf_app.rs）の表示と操作: 道具の行・ページ・拡大縮小・文字の選択・選択のメニュー。

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Vec2};
use paper_reader_shared::pdf_layout::{Anchor, Slice};
use paper_reader_shared::pdf_panels::Step;
use paper_reader_shared::zoom::{MAX_ZOOM, MIN_ZOOM, step_zoom, zoom_label};

use crate::dom::Shortcut;
use crate::pdf_guide::{self, Ask};
use crate::pdf_reading::{self, Geo, Mode, geo};
use crate::pdf_select::{draw_selection, select, sync_menu};
use crate::pdf_state::{Dark, Event, Point, RERENDER_DELAY, Sel, View};
use crate::pdf_touch;
use crate::theme::{self, Palette};

/// 道具の行に残り時間を出すのに要る、右側の空き（px）
const ETA_MIN_ROOM: f32 = 150.0;
/// ホイール・トラックパッドの拡大の効き（egui の zoom_delta をこの乗にする。マウスの 1 目盛りで約 1.3 倍）
/// 2 本の指のピンチは、指に付いて動くようそのまま使う（pdf_touch.rs）
const ZOOM_SPEED: f32 = 0.27;
/// 移った先の上に空ける余白（点）
const JUMP_PAD: f32 = 16.0;
/// 列の外にあるものの印の幅（画面の px）
const MARK_W: f32 = 3.0;
/// 指で押した画像を拡大して見せるまでの時間（秒。egui のダブルクリックの間隔 0.3 秒より少し長く）
const IMAGE_TAP_DELAY: f64 = 0.32;
/// 付箋の印の幅の半分と高さ（画面の px）
const BOOKMARK_MARK_W: f32 = 4.0;
const BOOKMARK_MARK_H: f32 = 18.0;

/// PDF を開いていないとき（開いている途中）。
pub fn blank(ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    egui::CentralPanel::default_margins()
        .frame(egui::Frame::new().fill(p.bg))
        .show(ui, |_| {});
}

pub fn show(view: &mut View, ui: &mut egui::Ui, events: &mut Vec<Event>) {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let now = ctx.input(|i| i.time);
    let dark = match view.dark {
        Dark::Auto => ctx.theme() == egui::Theme::Dark,
        Dark::On => true,
        Dark::Off => false,
    };
    // 目次は最初のページを描いてから頼む（Worker が全ページを読むあいだ、最初の表示を待たせない）
    quote_from_link(view);
    // 列の割り出し（スマホの「読む」表示）は、もっと先に済ませる
    if view.reading.needs_request()
        && view.tex.iter().any(Option::is_some)
        && !view.reading_view.is_sampling()
    {
        let req = view.take_req();
        view.reading.request(view.doc, req);
    }
    view.reading.sample(
        now * 1000.0,
        view.current_page.saturating_sub(1) as usize,
        view.page_frac,
    );
    toolbar(view, ui, &p, now);
    keys(view, &ctx, now, events);
    egui::CentralPanel::default_margins()
        .frame(egui::Frame::new().fill(p.bg))
        .show(ui, |ui| pages(view, ui, &p, now, dark, events));
    read_aloud(view);
}

/// 読み上げ用の表示を使っているとき、今のページの文字を渡す（ページが変わったときだけ）。
fn read_aloud(view: &mut View) {
    if !crate::a11y::active() {
        view.read_page = 0;
        return;
    }
    let page = view.current_page;
    let Some(i) = (page as usize).checked_sub(1) else {
        return;
    };
    if view.read_page == page || i >= view.pages.len() {
        return;
    }
    view.ensure_text(i);
    if let Some(glyphs) = view.glyphs(i) {
        let text =
            paper_reader_shared::pdf_text::text_of(glyphs, 0, glyphs.len().saturating_sub(1));
        crate::a11y::set_pdf_text(page, &text);
        view.read_page = page;
    }
}

/// 共有リンクの引用（#93）: そのページの文字が届いたら探して選ぶ（見つからなければ何もしない）。
fn quote_from_link(view: &mut View) {
    let Some((page, quote)) = view.pending_quote.clone() else {
        return;
    };
    view.ensure_text(page);
    match &view.text[page] {
        crate::pdf_state::PageText::Ready(glyphs) => {
            if let Some((a, b)) = paper_reader_shared::pdf_text::find_text(glyphs, &quote) {
                view.sel = Some(Sel { page, a, b });
            }
            view.pending_quote = None;
        }
        crate::pdf_state::PageText::Failed => view.pending_quote = None,
        _ => {}
    }
}

// ───────────── 道具の行 ─────────────

fn toolbar(view: &mut View, ui: &mut egui::Ui, p: &Palette, now: f64) {
    egui::Panel::top("pdf_toolbar")
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(p.bg)
                .inner_margin(egui::Margin::symmetric(10, 6)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                match &view.guide {
                    Some(g) => {
                        let ends = (g.at_start, g.at_end);
                        guide_buttons(view, ui, ends);
                    }
                    None if crate::touch_select::is_touch_device()
                        && view.reading_view.is_ready() =>
                    {
                        mode_switch(view, ui, now);
                    }
                    None => zoom_buttons(view, ui, now),
                }
                let (label, tip) = view.dark.label();
                if ui.button(label).on_hover_text(tip).clicked() {
                    view.set_dark(view.dark.next());
                }
                if let Some(at) = view.reading.menu(ui, p, now * 1000.0) {
                    view.scroll_to_point = Some(at);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} / {}", view.current_page, view.pages.len()))
                            .color(p.weak),
                    );
                    // 狭い画面（スマホ）では出さない（「☰ 目次」の中に出す）
                    if let Some((eta, tip)) = view.reading.eta(now * 1000.0)
                        && ui.available_width() > ETA_MIN_ROOM
                    {
                        ui.label(
                            RichText::new(eta)
                                .size(crate::theme::caption())
                                .color(p.weak),
                        )
                        .on_hover_text(tip);
                    }
                    if let Some(e) = &view.error {
                        ui.label(RichText::new(e).small().color(p.error));
                    }
                });
            });
        });
}

/// 指の画面: 本文の列だけの「読む」表示と、紙面の切り替え（ダブルタップでも）。
fn mode_switch(view: &mut View, ui: &mut egui::Ui, now: f64) {
    let before = if view.reading_view.is_reading() {
        Mode::Read
    } else {
        Mode::Paper
    };
    let mut mode = before;
    theme::segmented(
        ui,
        &mut mode,
        &[(Mode::Read, "読む"), (Mode::Paper, "紙面")],
    );
    if mode != before && !view.touch.is_animating() {
        let avail = view.last_avail;
        // 道具の行で選んだものだけを、次に開いたときの表示として覚える（ダブルタップは一時的に見るだけ）
        view.reading_view.choose(mode);
        // 画面の上の方で読んでいる所を保つ
        pdf_touch::toggle(view, avail, Vec2::new(avail.x / 2.0, avail.y * 0.2), now);
        ui.ctx().request_repaint();
    }
}

fn zoom_buttons(view: &mut View, ui: &mut egui::Ui, now: f64) {
    let zoom = f64::from(view.zoom);
    if ui
        .add_enabled(zoom > MIN_ZOOM + 1e-6, egui::Button::new("−"))
        .on_hover_text("縮小（Ctrl／⌘＋ホイール・ピンチでも）")
        .clicked()
    {
        zoom_about(view, step_zoom(zoom, -1) as f32, None, now);
    }
    if ui
        .button(RichText::new(zoom_label(zoom)).monospace())
        .on_hover_text("幅に合わせる")
        .clicked()
    {
        zoom_about(view, 1.0, None, now);
    }
    if ui
        .add_enabled(zoom < MAX_ZOOM - 1e-6, egui::Button::new("＋"))
        .on_hover_text("拡大（Ctrl／⌘＋ホイール・ピンチでも）")
        .clicked()
    {
        zoom_about(view, step_zoom(zoom, 1) as f32, None, now);
    }
}

/// ダブルタップの拡大（#114）のあいだ、拡大のボタンの代わりに出す（払う動きをしなくても進めるように）。
fn guide_buttons(view: &mut View, ui: &mut egui::Ui, (at_start, at_end): (bool, bool)) {
    if ui
        .add_enabled(!at_start, egui::Button::new("‹ 前"))
        .on_hover_text("前の位置へ（右へ払っても）")
        .clicked()
    {
        view.guide_ask = Some(Ask::Move(Step::Prev));
    }
    if ui
        .add_enabled(!at_end, egui::Button::new("次 ›"))
        .on_hover_text("次の位置へ（左へ払っても）")
        .clicked()
    {
        view.guide_ask = Some(Ask::Move(Step::Next));
    }
    if ui
        .button("戻す")
        .on_hover_text("元の大きさに戻す（ダブルタップでも）")
        .clicked()
    {
        view.guide_ask = Some(Ask::Leave);
    }
}

/// Ctrl（⌘）＋ ＋／−／0、E（解説）、Esc（選択を外す）。PDF の表示に入力しているときだけ届く。
fn keys(view: &mut View, ctx: &egui::Context, now: f64, events: &mut Vec<Event>) {
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    let (dir, explain, clear) = ctx.input(|i| {
        let cmd = i.modifiers.command;
        let dir = if cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)) {
            Some(1)
        } else if cmd && i.key_pressed(egui::Key::Minus) {
            Some(-1)
        } else if cmd && i.key_pressed(egui::Key::Num0) {
            Some(0)
        } else {
            None
        };
        (
            dir,
            i.key_pressed(egui::Key::E) && i.modifiers.is_none(),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if let Some(dir) = dir {
        zoom_about(view, step_zoom(f64::from(view.zoom), dir) as f32, None, now);
    }
    if explain {
        events.push(Event::Shortcut(Shortcut::Explain));
    }
    if clear {
        view.sel = None;
        view.committed = None;
        view.menu_open = false;
        events.push(Event::Shortcut(Shortcut::ClearSelection));
    }
}

// ───────────── 拡大縮小 ─────────────

/// 拡大率を変え、`anchor`（画面の座標。None なら表示の真ん中）の下にある位置を保つようスクロールを決める。
fn zoom_about(view: &mut View, zoom: f32, anchor: Option<Pos2>, now: f64) {
    // 自分で拡大率を変えたら、ダブルタップの拡大はやめる（その場所のまま、自由に動かせる）
    view.guide = None;
    view.guide_ask = None;
    let avail = view.last_avail;
    let drawn = view.last_scale > 0.0 && view.last_inner.is_finite();
    let at = if drawn {
        anchor.unwrap_or(view.last_inner.center()) - view.last_inner.min
    } else {
        Vec2::ZERO
    };
    if view.reading_view.is_reading() {
        let Some(l) = pdf_reading::to_paper(view, avail, at) else {
            return;
        };
        let ratio = zoom / view.zoom;
        view.set_zoom_unsaved(l.zoom, now);
        view.last_offset = l.offset;
        return zoom_about(view, l.zoom * ratio, anchor, now);
    }
    let old = geo(view, avail);
    let old_zoom = view.zoom;
    view.set_zoom(zoom, now);
    if !drawn || (view.zoom - old_zoom).abs() < 1e-6 {
        return;
    }
    let new = geo(view, avail);
    let point = (view.last_offset + at - Vec2::new(old.left, 0.0)) / old.scale;
    let offset = point * new.scale + Vec2::new(new.left, 0.0) - at;
    view.jump(offset.max(Vec2::ZERO));
}

// ───────────── ページ ─────────────

fn pages(
    view: &mut View,
    ui: &mut egui::Ui,
    p: &Palette,
    now: f64,
    dark: bool,
    events: &mut Vec<Event>,
) {
    let ctx = ui.ctx().clone();
    let avail = ui.available_size();
    let touch = crate::touch_select::is_touch_device();
    pdf_reading::request_measures(view);
    keep_place_on_resize(view, avail);
    view.last_avail = avail;

    // Ctrl（⌘）＋ホイール・トラックパッドのピンチ。ポインタの位置を中心に
    let (zoom_delta, hover, fingers) = ctx.input(|i| {
        (
            i.zoom_delta(),
            i.pointer.hover_pos(),
            i.multi_touch().is_some(),
        )
    });
    if !(touch && fingers)
        && (zoom_delta - 1.0).abs() > 1e-4
        && let Some(at) = hover.filter(|h| view.last_inner.contains(*h))
    {
        zoom_about(view, view.zoom * zoom_delta.powf(ZOOM_SPEED), Some(at), now);
    }
    let over_popup = |at| ctx.layer_id_at(at).is_some_and(|l| l != ui.layer_id());
    if touch {
        pdf_touch::update(view, &ctx, avail, now, over_popup);
    }
    pdf_guide::follow_finger(view, &ctx, over_popup);
    pdf_guide::update(view, &ctx, avail, now);
    jumps(view, avail);

    let g = geo(view, avail);
    let mut area = egui::ScrollArea::both()
        .id_salt(("pdf", view.doc))
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            // 指の動きは pdf_touch.rs が決める（向きの固定・読む表示の横の固定）
            drag: if touch || view.guide.is_some() {
                egui::scroll_area::DragScroll::Never
            } else {
                egui::scroll_area::DragScroll::OnTouch
            },
            ..Default::default()
        });
    if let Some(offset) = view.scroll_offset {
        area = area.scroll_offset(offset);
        view.offset_frames = view.offset_frames.saturating_sub(1);
        if view.offset_frames == 0 {
            view.scroll_offset = None;
        }
        ctx.request_repaint();
    } else if let Some(offset) = pdf_guide::pinned(view) {
        area = area.scroll_offset(offset);
    }
    let out = area.show_viewport(ui, |ui, viewport| {
        let sense = if touch {
            Sense::click()
        } else {
            Sense::click_and_drag()
        };
        let (rect, resp) = ui.allocate_exact_size(g.content, sense);
        let place = Place {
            origin: rect.min,
            geo: g,
        };
        draw_pages(view, ui, p, place, viewport, now, dark);
        select(view, ui, &resp, place, events);
        draw_selection(view, ui, p, place);
        sync_menu(view, ui, place);
    });
    width_button(view, ui, out.inner_rect);
    // 指で押した画像は、ダブルタップでないと分かってから拡大して見せる
    if let Some((at, page, b)) = view.image_tap {
        if now - at >= IMAGE_TAP_DELAY {
            view.image_tap = None;
            view.request_image_zoom(page, b);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
    view.last_inner = out.inner_rect;
    view.last_offset = out.state.clamped_offset();
    view.last_scale = g.scale;
}

/// 画面の大きさが変わって（回した・シートや仕切りを動かした）倍率が変わるとき、上端に見えている所を保つ。
fn keep_place_on_resize(view: &mut View, avail: Vec2) {
    if view.last_avail.x <= 0.0 || view.guide.is_some() {
        return;
    }
    let old = geo(view, view.last_avail);
    let new = geo(view, avail);
    if (old.scale - new.scale).abs() < 1e-4 && (old.left - new.left).abs() < 0.5 {
        return;
    }
    view.touch.stop();
    let from = view.scroll_offset.unwrap_or(view.last_offset);
    let x = ((from.x - old.left) / old.scale * new.scale + new.left).max(0.0);
    let to = Vec2::new(x, from.y / old.scale * new.scale);
    view.last_offset = to;
    view.jump(to);
}

/// 頼まれたページ・位置（目次・付箋・共有リンク）へ移る。
fn jumps(view: &mut View, avail: Vec2) {
    if view.scroll_to_page.is_none() && view.scroll_to_point.is_none() {
        return;
    }
    let g = geo(view, avail);
    view.touch.stop();
    if let Some(page) = view.scroll_to_page.take()
        && let Some(top) = view.layout().page_top(page as usize - 1)
    {
        let gap = if view.reading_view.is_reading() {
            0.0
        } else {
            JUMP_PAD / 2.0
        };
        view.jump(Vec2::new(0.0, (top - gap).max(0.0) * g.scale));
    }
    // 目次・付箋から: 見出しが上端の少し下に来るように
    if let Some(Point { page, x, y }) = view.scroll_to_point.take()
        && let Some(page) = (page as usize)
            .checked_sub(1)
            .filter(|i| *i < view.pages.len())
    {
        let to = Anchor {
            page,
            x: x.unwrap_or(0.0),
            y,
        };
        let top = view.layout().page_top(page).unwrap_or(0.0);
        if let Some((_, y)) = view.layout().to_content(to) {
            // ページの頭の近くなら、ページへ移るときと同じ位置（前のページの下端を見せず、ページの番号がずれない）
            let at = (y - JUMP_PAD).max(top - JUMP_PAD / 2.0).max(0.0) * g.scale;
            let x = if view.reading_view.is_reading() {
                0.0
            } else {
                view.last_offset.x
            };
            view.jump(Vec2::new(x, at));
        }
    }
}

/// 紙面を拡大しているとき、その幅を本文の幅として覚えるボタン。決めた幅があれば、自動に戻すボタン。
fn width_button(view: &mut View, ui: &egui::Ui, inner: Rect) {
    let usable = crate::touch_select::is_touch_device()
        && !view.reading_view.is_reading()
        && view.guide.is_none()
        && !view.touch.is_animating()
        && view.sel.is_none();
    let zoomed = view.zoom > 1.05;
    if !usable || !(zoomed || view.reading_view.has_fixed_width()) {
        return;
    }
    egui::Area::new(egui::Id::unique(("pdf_width", view.doc)))
        .fixed_pos(inner.center_bottom() - Vec2::new(0.0, 12.0))
        .pivot(egui::Align2::CENTER_BOTTOM)
        .show(ui.ctx(), |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            if zoomed {
                if theme::primary_button(ui, "この幅で読む", true).clicked() {
                    pdf_reading::fix_width(view);
                }
            } else if theme::secondary_button(ui, "幅を自動に戻す").clicked() {
                pdf_reading::unfix_width(view);
            }
        });
}

/// 並べたものの、画面での置き場所。
#[derive(Clone, Copy)]
pub(crate) struct Place {
    /// 中身の左上（画面の座標）
    pub origin: Pos2,
    pub geo: Geo,
}

impl Place {
    /// 画面の座標を、ページの点の座標に。ページの外なら縦にいちばん近いページ。
    pub(crate) fn to_page(self, view: &View, at: Pos2) -> Option<Anchor> {
        pdf_reading::anchor_at(view, self.geo, Vec2::ZERO, at - self.origin)
    }

    /// ページの点の枠を、画面の座標に。
    pub(crate) fn to_screen(
        self,
        view: &View,
        page: usize,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
    ) -> Option<Rect> {
        let b = paper_reader_shared::pdf_render::ImageBox { x0, y0, x1, y1 };
        pdf_reading::to_screen(view, self.geo, self.origin, page, b)
    }
}

fn draw_pages(
    view: &mut View,
    ui: &egui::Ui,
    p: &Palette,
    place: Place,
    viewport: Rect,
    now: f64,
    dark: bool,
) {
    let ctx = ui.ctx();
    let scale = place.geo.scale;
    let settled = now - view.zoom_changed > RERENDER_DELAY && !view.touch.is_animating();
    let (y0, y1, h) = (
        viewport.top() / scale,
        viewport.bottom() / scale,
        viewport.height() / scale,
    );
    let range = |a: f32, b: f32| -> Vec<Slice> {
        let l = view.layout();
        l.slices[l.visible(a, b)].to_vec()
    };
    // 少し先まで描いておく（スクロールしたときに白いページを見せない）。絵を残すのは見えている所の前後
    let (seen, ahead, keep) = (
        range(y0, y1),
        range(y0 - h, y1 + h),
        range(y0 - 2.0 * h, y1 + 2.0 * h),
    );
    if let Some(at) = view.layout().to_page(0.0, y0 + 1.0 / scale) {
        view.current_page = at.page as u32 + 1;
        view.page_frac = (at.y / view.pages[at.page].height.max(1.0)).clamp(0.0, 1.0);
    }
    for s in &seen {
        view.ensure_text(s.page);
    }
    for s in seen.iter().chain(&ahead) {
        view.ensure_render(s.page, scale * ctx.pixels_per_point(), dark, settled);
    }
    let reading = view.reading_view.is_reading();
    for s in &ahead {
        draw_slice(view, ui, p, place, s, dark);
        if reading {
            page_label(view, ui, p, place, s);
            marks(view, ui, p, place, s);
        }
    }
    if let (Some(a), Some(b)) = (keep.first(), keep.last()) {
        view.release_far(a.page..b.page + 1);
    }
    if !settled || view.pending.iter().any(Option::is_some) {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// 切り片を描く（ページの絵の、見せる範囲だけ）。
fn draw_slice(view: &View, ui: &egui::Ui, p: &Palette, place: Place, s: &Slice, dark: bool) {
    let page = place.geo.page_rect(place.origin, s, view.pages[s.page]);
    let mut clip = place.geo.clip_rect(place.origin, s);
    let bg = if dark {
        theme::PDF_DARK_PAGE
    } else {
        Color32::WHITE
    };
    let painter = if view.reading_view.is_reading() {
        // 画面の幅いっぱいを紙の色にする（列の外に地の色の筋を見せない）
        let full = ui.clip_rect();
        clip = clip.intersect(full);
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(full.x_range(), clip.y_range()),
            0.0,
            bg,
        );
        ui.painter().with_clip_rect(clip)
    } else {
        let painter = ui.painter().clone();
        painter.rect_filled(page.translate(Vec2::new(0.0, 1.5)), 2.0, p.card_stroke);
        painter.rect_filled(page, 0.0, bg);
        painter
    };
    match &view.tex[s.page] {
        Some(t) => {
            painter.image(
                t.tex.id(),
                page,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.text(
                clip.center(),
                egui::Align2::CENTER_CENTER,
                "…",
                egui::FontId::proportional(crate::theme::heading()),
                p.weak,
            );
        }
    }
    // 付箋（#112）: ページの左端（読む表示では画面の左端）に、貼った位置の印
    if let Some(spot) = view
        .bookmark
        .filter(|b| b.page as usize == s.page + 1 && (s.clip.y0..=s.clip.y1).contains(&b.y))
    {
        let y = page.top() + spot.y * s.k * place.geo.scale;
        let x = page.left().max(ui.clip_rect().left());
        let mark = Rect::from_min_max(
            Pos2::new(x - BOOKMARK_MARK_W, y),
            Pos2::new(x + BOOKMARK_MARK_W, y + BOOKMARK_MARK_H),
        );
        ui.painter().rect_filled(mark, 2.0, theme::BOOKMARK);
    }
}

/// ページの境目に番号を出す（ページの最後の切り片の下）。
fn page_label(view: &View, ui: &egui::Ui, p: &Palette, place: Place, s: &Slice) {
    let l = view.layout();
    let next = l.slices.partition_point(|n| n.top <= s.top);
    let Some(n) = l.slices.get(next).filter(|n| n.page != s.page) else {
        return;
    };
    let y = place.origin.y + (s.bottom() + n.top) / 2.0 * place.geo.scale;
    ui.painter().text(
        Pos2::new(ui.clip_rect().center().x, y),
        egui::Align2::CENTER_CENTER,
        format!("{}", n.page + 1),
        egui::FontId::proportional(crate::theme::caption()),
        p.weak,
    );
}

/// 列の外にあるもの（余白の注・はみ出す図・見出しの番号）の印を、画面の端に出す。
fn marks(view: &View, ui: &egui::Ui, p: &Palette, place: Place, s: &Slice) {
    if view.touch.peek != 0.0 {
        return;
    }
    let screen = ui.clip_rect();
    for o in view.reading_view.outside(s) {
        let y = |y: f32| place.origin.y + (s.top + (y - s.clip.y0) * s.k) * place.geo.scale;
        let x = if o.left {
            screen.left()
        } else {
            screen.right() - MARK_W
        };
        let r = Rect::from_min_max(
            Pos2::new(x, y(o.y0)),
            Pos2::new(x + MARK_W, y(o.y1).max(y(o.y0) + 8.0)),
        );
        ui.painter()
            .rect_filled(r, 1.5, p.accent.gamma_multiply(0.55));
    }
}
