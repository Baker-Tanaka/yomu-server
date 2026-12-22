//! PDF ビューア（pdf_app.rs）の表示と操作: 道具の行・ページ・拡大縮小・文字の選択・選択のメニュー。

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Vec2};
use paper_reader_shared::Mode;
use paper_reader_shared::pdf_panels::Step;
use paper_reader_shared::pdf_text::{
    bounds_of, context_of, glyph_at, image_at, nearest_glyph, secondary_click_range, text_of,
    word_range,
};
use paper_reader_shared::zoom::{MAX_ZOOM, MIN_ZOOM, step_zoom, zoom_label};

use crate::dom::{SelectionInfo, Shortcut};
use crate::pdf_app::{Dark, Event, PAD_PT, RERENDER_DELAY, Sel, View};
use crate::pdf_guide::{self, Ask};
use crate::theme::{self, Palette};

/// 道具の行に残り時間を出すのに要る、右側の空き（px）
const ETA_MIN_ROOM: f32 = 150.0;
/// 縦のスクロールバーの分（幅に合わせるときに引く）
const SCROLLBAR: f32 = 12.0;
/// ホイール・ピンチの拡大の効き（egui の zoom_delta をこの乗にする。マウスの 1 目盛りで約 1.3 倍）
const ZOOM_SPEED: f32 = 0.27;
/// 長押しのあと、範囲を広げ始める指の動き（画面の px）
const TOUCH_SLOP: f32 = 8.0;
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
    if view.reading.needs_request() && view.tex.iter().any(Option::is_some) {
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
        let text = text_of(glyphs, 0, glyphs.len().saturating_sub(1));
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
        crate::pdf_app::PageText::Ready(glyphs) => {
            if let Some((a, b)) = paper_reader_shared::pdf_text::find_text(glyphs, &quote) {
                view.sel = Some(Sel { page, a, b });
            }
            view.pending_quote = None;
        }
        crate::pdf_app::PageText::Failed => view.pending_quote = None,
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

/// 中身の幅（表示より狭ければ表示の幅にし、ページは真ん中に置く）。
fn content_width(view: &View, avail_w: f32, scale: f32) -> f32 {
    avail_w.max((view.max_w + 2.0 * PAD_PT) * scale)
}

/// いちばん幅の広いページの左端（中身の座標）。ページはみな真ん中に置くので、横の位置はこれを基準にする。
fn left_edge(view: &View, avail_w: f32, scale: f32) -> f32 {
    (content_width(view, avail_w, scale) - view.max_w * scale) / 2.0
}

/// 拡大率を変え、`anchor`（画面の座標。None なら表示の真ん中）の下にある位置を保つようスクロールを決める。
fn zoom_about(view: &mut View, zoom: f32, anchor: Option<Pos2>, now: f64) {
    // 自分で拡大率を変えたら、ダブルタップの拡大はやめる（その場所のまま、自由に動かせる）
    view.guide = None;
    view.guide_ask = None;
    let old_zoom = view.zoom;
    let old_scale = view.last_scale;
    view.set_zoom(zoom, now);
    if old_scale <= 0.0 || !view.last_inner.is_finite() || (view.zoom - old_zoom).abs() < 1e-6 {
        return;
    }
    let new_scale = old_scale / old_zoom * view.zoom;
    let avail_w = view.last_avail_w;
    let anchor = anchor.unwrap_or(view.last_inner.center()) - view.last_inner.min;
    let off = view.last_offset;
    // 中身の座標 → ページの点の座標（横は幅の広いページの左端から）→ 新しい倍率の中身の座標
    let x_pt = (off.x + anchor.x - left_edge(view, avail_w, old_scale)) / old_scale;
    let y_pt = (off.y + anchor.y) / old_scale;
    let x = left_edge(view, avail_w, new_scale) + x_pt * new_scale;
    let y = y_pt * new_scale;
    view.jump(Vec2::new((x - anchor.x).max(0.0), (y - anchor.y).max(0.0)));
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
    let fit = ((avail.x - SCROLLBAR) / (view.max_w + 2.0 * PAD_PT)).max(0.05);

    // Ctrl（⌘）＋ホイール・ピンチ（egui が zoom_delta にまとめる）。ポインタの位置を中心に
    let (zoom_delta, hover) = ctx.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
    if (zoom_delta - 1.0).abs() > 1e-4
        && let Some(at) = hover.filter(|h| view.last_inner.contains(*h))
    {
        zoom_about(view, view.zoom * zoom_delta.powf(ZOOM_SPEED), Some(at), now);
    }
    pdf_guide::follow_finger(view, &ctx, |at| {
        ctx.layer_id_at(at).is_some_and(|l| l != ui.layer_id())
    });
    pdf_guide::update(view, &ctx, avail, fit, now);
    let scale = fit * view.zoom;

    let content = Vec2::new(content_width(view, avail.x, scale), view.total_h * scale);
    let mut area = egui::ScrollArea::both()
        .id_salt(("pdf", view.doc))
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            // 長押しで選んでいる間は、指のドラッグで範囲を広げる（スクロールしない）
            // ダブルタップの拡大のあいだは、払う動きで次の位置へ移る
            drag: if view.touch_selecting || view.guide.is_some() {
                egui::scroll_area::DragScroll::Never
            } else {
                egui::scroll_area::DragScroll::OnTouch
            },
            ..Default::default()
        });
    if let Some(page) = view.scroll_to_page.take() {
        let i = page as usize - 1;
        view.jump(Vec2::new(0.0, (view.tops[i] - PAD_PT / 2.0) * scale));
    }
    // 目次から: 見出しが上端の少し下に来るように
    if let Some((page, y)) = view.scroll_to_point.take()
        && let Some(top) = (page as usize)
            .checked_sub(1)
            .and_then(|i| view.tops.get(i))
    {
        // ページの頭の近くなら、ページへ移るときと同じ位置（前のページの下端を見せず、ページの番号がずれない）
        let at = (top + y - PAD_PT).max(top - PAD_PT / 2.0).max(0.0) * scale;
        view.jump(Vec2::new(view.last_offset.x, at));
    }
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
        let sense = if crate::touch_select::is_touch_device() {
            Sense::click()
        } else {
            Sense::click_and_drag()
        };
        let (rect, resp) = ui.allocate_exact_size(content, sense);
        let rects = page_rects(view, rect.min, content.x, scale);
        draw_pages(view, ui, p, &rects, viewport, rect.min, scale, now, dark);
        select(view, ui, &resp, &rects, scale, events);
        draw_selection(view, ui, p, &rects, scale);
        sync_menu(view, ui, &rects, scale);
    });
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
    view.last_scale = scale;
    view.last_avail_w = avail.x;
}

/// 各ページの画面の座標の枠。
fn page_rects(view: &View, origin: Pos2, content_w: f32, scale: f32) -> Vec<Rect> {
    view.pages
        .iter()
        .zip(&view.tops)
        .map(|(page, top)| {
            let size = Vec2::new(page.width, page.height) * scale;
            let x = (content_w - size.x) / 2.0;
            Rect::from_min_size(origin + Vec2::new(x, top * scale), size)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn draw_pages(
    view: &mut View,
    ui: &egui::Ui,
    p: &Palette,
    rects: &[Rect],
    viewport: Rect,
    origin: Pos2,
    scale: f32,
    now: f64,
    dark: bool,
) {
    let ctx = ui.ctx();
    let painter = ui.painter();
    let visible = viewport.translate(origin.to_vec2());
    // 少し先まで描いておく（スクロールしたときに白いページを見せない）
    let ahead = visible.expand2(Vec2::new(0.0, visible.height()));
    let keep_area = visible.expand2(Vec2::new(0.0, visible.height() * 2.0));
    let want = scale * ctx.pixels_per_point();
    let settled = now - view.zoom_changed > RERENDER_DELAY;
    // 絵を残すページの範囲（見えている所の前後）
    let mut keep: Option<(usize, usize)> = None;
    let mut current = None;
    for (i, r) in rects.iter().enumerate() {
        if r.intersects(keep_area) {
            keep = Some(keep.map_or((i, i + 1), |(a, b)| (a.min(i), b.max(i + 1))));
        }
        if current.is_none() && r.bottom() > visible.top() + 1.0 {
            current = Some(i as u32 + 1);
            view.page_frac = ((visible.top() - r.top()) / r.height().max(1.0)).clamp(0.0, 1.0);
        }
        if !r.intersects(ahead) {
            continue;
        }
        view.ensure_render(i, want, dark, settled);
        if r.intersects(visible) {
            view.ensure_text(i);
        }
        let bg = if dark {
            theme::PDF_DARK_PAGE
        } else {
            Color32::WHITE
        };
        painter.rect_filled(r.translate(Vec2::new(0.0, 1.5)), 2.0, p.card_stroke);
        painter.rect_filled(*r, 0.0, bg);
        match &view.tex[i] {
            Some(t) => {
                painter.image(
                    t.tex.id(),
                    *r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    "…",
                    egui::FontId::proportional(crate::theme::heading()),
                    p.weak,
                );
            }
        }
        // 付箋（#112）: ページの左端に、貼った位置の印
        if let Some(spot) = view.bookmark.filter(|b| b.page as usize == i + 1) {
            let y = r.top() + spot.y * scale;
            let mark = Rect::from_min_max(
                Pos2::new(r.left() - BOOKMARK_MARK_W, y),
                Pos2::new(r.left() + BOOKMARK_MARK_W, y + BOOKMARK_MARK_H),
            );
            painter.rect_filled(mark, 2.0, theme::BOOKMARK);
        }
    }
    view.current_page = current.unwrap_or(view.pages.len() as u32);
    if let Some((a, b)) = keep {
        view.release_far(a..b);
    }
    if !settled || view.pending.iter().any(Option::is_some) {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

// ───────────── 選択 ─────────────

/// 画面の座標を、ページの点の座標に。ページの外なら縦にいちばん近いページ。
fn to_page(rects: &[Rect], at: Pos2, scale: f32) -> Option<(usize, f32, f32)> {
    let i = rects.iter().position(|r| r.contains(at)).or_else(|| {
        rects
            .iter()
            .enumerate()
            .min_by(|a, b| {
                let d = |r: &Rect| (r.center().y - at.y).abs();
                d(a.1).total_cmp(&d(b.1))
            })
            .map(|(i, _)| i)
    })?;
    let r = rects[i];
    Some((i, (at.x - r.min.x) / scale, (at.y - r.min.y) / scale))
}

/// 同じページの中で、点にいちばん近い文字（ドラッグで範囲を広げるとき）。
fn glyph_on_page(view: &View, rects: &[Rect], page: usize, at: Pos2, scale: f32) -> Option<usize> {
    let r = rects.get(page)?;
    let (x, y) = ((at.x - r.min.x) / scale, (at.y - r.min.y) / scale);
    nearest_glyph(view.glyphs(page)?, x, y)
}

fn select(
    view: &mut View,
    ui: &egui::Ui,
    resp: &egui::Response,
    rects: &[Rect],
    scale: f32,
    events: &mut Vec<Event>,
) {
    let pos = resp.interact_pointer_pos();
    let touch = crate::touch_select::is_touch_device();
    // 指のダブルタップ: その段を画面の幅に拡大する・元に戻す（#114）
    if touch && resp.double_clicked() {
        view.image_tap = None;
        view.guide_ask = if view.guide.is_some() {
            Some(Ask::Leave)
        } else {
            pos.and_then(|at| to_page(rects, at, scale))
                .map(|(page, x, y)| Ask::Start { page, x, y })
        };
        ui.ctx().request_repaint();
        return;
    }
    // 語を選ぶ（ダブルクリック・長押し）
    if (resp.double_clicked() || resp.long_touched())
        && let Some((page, x, y)) = pos.and_then(|at| to_page(rects, at, scale))
        && let Some(glyphs) = view.glyphs(page)
        && let Some(i) = glyph_at(glyphs, x, y)
    {
        let (a, b) = word_range(glyphs, i);
        view.sel = Some(Sel { page, a, b });
        view.drag_anchor = None;
        if resp.long_touched() {
            view.touch_selecting = true;
            view.drag_anchor = Some((page, a));
            view.touch_origin = pos;
        }
        commit(view, events);
        return;
    }
    // 長押しのあと、指を離すまでドラッグで範囲を広げる
    if view.touch_selecting {
        let (down, at) = ui.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
        // 指を置いたまま動かしたときだけ広げる（置いたままなら長押しで選んだ語のまま）。
        // 指を離したフレームの位置は使わない（eframe が離した位置をずらして報告することがある）
        let moved = down
            && at
                .zip(view.touch_origin)
                .is_some_and(|(a, o)| a.distance(o) > TOUCH_SLOP);
        if moved
            && let (Some((page, anchor)), Some(at)) = (view.drag_anchor, at)
            && let Some(g) = glyph_on_page(view, rects, page, at, scale)
        {
            let (wa, wb) = view
                .sel
                .map_or((anchor, anchor), |s| (s.a.min(s.b), s.a.max(s.b)));
            // 選んだ語の端は保ったまま、指の側へ広げる
            let (a, b) = if g < anchor {
                (wb.max(anchor), g)
            } else {
                (wa.min(anchor), g)
            };
            view.sel = Some(Sel { page, a, b });
        }
        if !down {
            view.touch_selecting = false;
            view.drag_anchor = None;
            commit(view, events);
        }
        ui.ctx().request_repaint();
        return;
    }
    // マウスのドラッグで範囲を選ぶ
    if resp.drag_started()
        && let Some((page, x, y)) = pos.and_then(|at| to_page(rects, at, scale))
        && let Some(i) = view.glyphs(page).and_then(|g| nearest_glyph(g, x, y))
    {
        view.drag_anchor = Some((page, i));
        view.sel = Some(Sel { page, a: i, b: i });
        view.menu_open = false;
    }
    if resp.dragged()
        && let (Some((page, anchor)), Some(at)) = (view.drag_anchor, pos)
        && let Some(g) = glyph_on_page(view, rects, page, at, scale)
    {
        view.sel = Some(Sel {
            page,
            a: anchor,
            b: g,
        });
    }
    if resp.drag_stopped() && view.drag_anchor.take().is_some() {
        commit(view, events);
        return;
    }
    // 画像を押したら拡大して見せる（#71）。画像の上ではポインタを虫眼鏡にする
    let image_under = |view: &View, at: Pos2| {
        let (page, x, y) = to_page(rects, at, scale)?;
        let boxes = view.images.get(page)?;
        image_at(boxes, x, y).map(|i| (page, boxes[i]))
    };
    if resp.hovered()
        && let Some(at) = resp.hover_pos()
        && image_under(view, at).is_some()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
    }
    if resp.clicked()
        && let Some((page, b)) = pos.and_then(|at| image_under(view, at))
    {
        if touch {
            view.image_tap = Some((ui.input(|i| i.time), page, b));
            ui.ctx().request_repaint();
        } else {
            view.request_image_zoom(page, b);
        }
        return;
    }
    // 右クリック: HTML の本文と同じく、その語を選んで（選択の中ならそのまま）メニューを出す
    if resp.secondary_clicked()
        && let Some((page, x, y)) = pos.and_then(|at| to_page(rects, at, scale))
        && let Some(glyphs) = view.glyphs(page)
        && let Some(i) = glyph_at(glyphs, x, y)
    {
        let current = view.sel.filter(|s| s.page == page).map(|s| (s.a, s.b));
        let (a, b) = secondary_click_range(glyphs, current, i);
        view.sel = Some(Sel { page, a, b });
        view.drag_anchor = None;
        commit(view, events);
        view.menu_open = true;
        view.menu_shown = false;
        return;
    }
    // 何もない所を押したら選択を外す
    if resp.clicked() && view.sel.is_some() {
        view.sel = None;
        view.committed = None;
        view.menu_open = false;
    }
}

/// 選んだ範囲を解説ペインに渡し、近くにメニューを出す（同じ範囲は何度も渡さない）。
fn commit(view: &mut View, events: &mut Vec<Event>) {
    let Some(sel) = view.sel else {
        return;
    };
    if view.committed == Some(sel) {
        return;
    }
    let Some(glyphs) = view.glyphs(sel.page) else {
        return;
    };
    let text = text_of(glyphs, sel.a, sel.b);
    if text.is_empty() {
        return;
    }
    let context = context_of(glyphs, sel.a, sel.b);
    view.menu_open = true;
    view.menu_shown = false;
    view.committed = Some(sel);
    events.push(Event::Select(SelectionInfo {
        mode: Mode::detect(&text),
        text,
        context,
    }));
}

/// 選択のメニュー（HTML の本文と同じ DOM の #selection-menu）を出す・選択に合わせて動かす・閉じる。
/// DOM に触るのは、出すときと選択の枠が変わったとき（スクロール・拡大縮小）だけ。
fn sync_menu(view: &mut View, ui: &egui::Ui, rects: &[Rect], scale: f32) {
    let sel = view
        .sel
        .filter(|_| view.menu_open && !view.touch_selecting && view.drag_anchor.is_none());
    let Some(sel) = sel else {
        if view.menu_shown {
            crate::selection_menu::hide();
            view.menu_shown = false;
            view.menu_rect = None;
        }
        return;
    };
    let Some(glyphs) = view.glyphs(sel.page) else {
        return;
    };
    let rect = bounds_of(glyphs, sel.a, sel.b)
        .zip(rects.get(sel.page))
        .map(|((x0, y0, x1, y1), r)| {
            Rect::from_min_max(
                r.min + Vec2::new(x0, y0) * scale,
                r.min + Vec2::new(x1, y1) * scale,
            )
        })
        .filter(|r| ui.clip_rect().intersects(*r));
    if view.menu_shown && rect == view.menu_rect {
        return;
    }
    let css = rect.and_then(|r| to_css(ui.ctx(), r));
    if view.menu_shown {
        crate::selection_menu::place_pdf(css);
    } else {
        crate::selection_menu::show_pdf(&text_of(glyphs, sel.a, sel.b), css);
        view.menu_shown = true;
    }
    view.menu_rect = rect;
}

/// egui の画面の座標（点）を、ページの CSS px（`getBoundingClientRect` と同じ）にする。
fn to_css(ctx: &egui::Context, r: Rect) -> Option<crate::selection_menu::Rect> {
    let canvas = web_sys::window()?
        .document()?
        .get_element_by_id(crate::pdf_app::CANVAS_ID)?
        .get_bounding_client_rect();
    let z = f64::from(ctx.zoom_factor());
    Some((
        canvas.left() + f64::from(r.min.x) * z,
        canvas.top() + f64::from(r.min.y) * z,
        canvas.left() + f64::from(r.max.x) * z,
        canvas.top() + f64::from(r.max.y) * z,
    ))
}

/// 選んだ範囲を色で示す（同じ行の文字はつなげて 1 つの帯に）。
fn draw_selection(view: &View, ui: &egui::Ui, p: &Palette, rects: &[Rect], scale: f32) {
    let Some(sel) = view.sel else {
        return;
    };
    let (Some(glyphs), Some(r)) = (view.glyphs(sel.page), rects.get(sel.page)) else {
        return;
    };
    let (a, b) = (
        sel.a.min(sel.b),
        sel.a.max(sel.b).min(glyphs.len().saturating_sub(1)),
    );
    let color = p.accent.gamma_multiply(0.28);
    let painter = ui.painter();
    let to_screen = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::from_min_max(
            r.min + Vec2::new(x0, y0) * scale,
            r.min + Vec2::new(x1, y1) * scale,
        )
    };
    let mut band: Option<(f32, f32, f32, f32)> = None;
    for g in glyphs.get(a..=b).unwrap_or_default() {
        band = match band {
            Some((x0, y0, x1, y1))
                if (g.center_y() - (y0 + y1) / 2.0).abs() < 0.5 * (y1 - y0).max(g.height()) =>
            {
                Some((x0.min(g.x0), y0.min(g.y0), x1.max(g.x1), y1.max(g.y1)))
            }
            Some((x0, y0, x1, y1)) => {
                painter.rect_filled(to_screen(x0, y0, x1, y1), 2.0, color);
                Some((g.x0, g.y0, g.x1, g.y1))
            }
            None => Some((g.x0, g.y0, g.x1, g.y1)),
        };
    }
    if let Some((x0, y0, x1, y1)) = band {
        painter.rect_filled(to_screen(x0, y0, x1, y1), 2.0, color);
    }
}
