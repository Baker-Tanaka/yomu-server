//! PDF（pdf_ui.rs）の文字の選択と、そのメニュー・色。指のダブルタップでの表示の切り替えもここで受ける。

use eframe::egui::{self, Pos2, Rect};
use paper_reader_shared::Mode;
use paper_reader_shared::pdf_text::{
    bounds_of, context_of, glyph_at, image_at, nearest_glyph, secondary_click_range, text_of,
    word_range,
};

use crate::dom::SelectionInfo;
use crate::pdf_guide::Ask;
use crate::pdf_state::{Event, Sel, View};
use crate::pdf_touch;
use crate::pdf_ui::Place;
use crate::theme::Palette;

/// 長押しのあと、範囲を広げ始める指の動き（画面の px）
const TOUCH_SLOP: f32 = 8.0;
/// 画面の端の印（列の外にあるもの）を押したとみなす幅と、上下の余裕（px）
const MARK_HIT: f32 = 26.0;
const MARK_REACH: f32 = 12.0;

/// 画面の座標にあるページ（0 から）と、ページの点。
fn to_page(view: &View, place: Place, at: Pos2) -> Option<(usize, f32, f32)> {
    place.to_page(view, at).map(|a| (a.page, a.x, a.y))
}

/// 同じページの中で、点にいちばん近い文字（ドラッグで範囲を広げるとき）。
fn glyph_on_page(view: &View, place: Place, page: usize, at: Pos2) -> Option<usize> {
    let (on, x, y) = to_page(view, place, at)?;
    let y = match on.cmp(&page) {
        std::cmp::Ordering::Equal => y,
        // 隣のページまで動かしたら、選び始めたページの端まで
        std::cmp::Ordering::Less => 0.0,
        std::cmp::Ordering::Greater => view.pages.get(page)?.height,
    };
    nearest_glyph(view.glyphs(page)?, x, y)
}

pub(crate) fn select(
    view: &mut View,
    ui: &egui::Ui,
    resp: &egui::Response,
    place: Place,
    events: &mut Vec<Event>,
) {
    let pos = resp.interact_pointer_pos();
    let touch = crate::touch_select::is_touch_device();
    // 流れを止めるために触れただけなら、押したことにしない
    if touch && view.touch.gesture.swallows_tap() {
        return;
    }
    // 指のダブルタップ: 読む表示と紙面を切り替える。列の決まらない PDF は、段を画面の幅に拡大する・元に戻す（#114）
    if touch && resp.double_clicked() {
        view.image_tap = None;
        if view.reading_view.is_ready() && view.guide.is_none() {
            if let Some(at) = pos {
                let at = at - view.last_inner.min;
                let now = ui.input(|i| i.time);
                pdf_touch::toggle(view, view.last_avail, at, now);
            }
            ui.ctx().request_repaint();
            return;
        }
        view.guide_ask = if view.guide.is_some() {
            Some(Ask::Leave)
        } else {
            pos.and_then(|at| to_page(view, place, at))
                .map(|(page, x, y)| Ask::Start { page, x, y })
        };
        ui.ctx().request_repaint();
        return;
    }
    if touch
        && resp.clicked()
        && let Some(at) = pos
        && tap_on_edge(view, place, at)
    {
        ui.ctx().request_repaint();
        return;
    }
    // 語を選ぶ（ダブルクリック・長押し）
    let long = resp.long_touched() && !view.touch.gesture.owns_finger();
    if (resp.double_clicked() || long)
        && let Some((page, x, y)) = pos.and_then(|at| to_page(view, place, at))
        && let Some(glyphs) = view.glyphs(page)
        && let Some(i) = glyph_at(glyphs, x, y)
    {
        let (a, b) = word_range(glyphs, i);
        view.sel = Some(Sel { page, a, b });
        view.drag_anchor = None;
        if long {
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
            && let Some(g) = glyph_on_page(view, place, page, at)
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
    // ドラッグと分かるのは少し動いてからなので、選び始めは押した位置にする
    let pressed = ui.input(|i| i.pointer.press_origin()).or(pos);
    if resp.drag_started()
        && let Some((page, x, y)) = pressed.and_then(|at| to_page(view, place, at))
        && let Some(i) = view.glyphs(page).and_then(|g| nearest_glyph(g, x, y))
    {
        view.drag_anchor = Some((page, i));
        view.sel = Some(Sel { page, a: i, b: i });
        view.menu_open = false;
    }
    if resp.dragged()
        && let (Some((page, anchor)), Some(at)) = (view.drag_anchor, pos)
        && let Some(g) = glyph_on_page(view, place, page, at)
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
        let (page, x, y) = to_page(view, place, at)?;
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
    // （指の長押しも右クリックとして届くので、上で扱わなかったものはここでも選ばない）
    if resp.secondary_clicked()
        && !resp.long_touched()
        && let Some((page, x, y)) = pos.and_then(|at| to_page(view, place, at))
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

/// 読む表示で、画面の端の印（列の外にあるもの）を押したら、それが見えるまで横にずらす。
/// ずらしているあいだは、どこを押しても戻す。使ったら true。
fn tap_on_edge(view: &mut View, place: Place, at: Pos2) -> bool {
    if !view.reading_view.is_reading() {
        return false;
    }
    if view.touch.peek != 0.0 {
        view.touch.peek_to(0.0);
        return true;
    }
    let inner = view.last_inner;
    let left = at.x < inner.left() + MARK_HIT;
    if !left && at.x < inner.right() - MARK_HIT {
        return false;
    }
    let scale = place.geo.scale;
    let y = (at.y - place.origin.y) / scale;
    let Some(s) = view.layout().slice_at(y).copied() else {
        return false;
    };
    let page_y = s.clip.y0 + (y - s.top) / s.k;
    let reach = MARK_REACH / scale;
    let hit = view
        .reading_view
        .outside(&s)
        .into_iter()
        .find(|o| o.left == left && page_y > o.y0 - reach && page_y < o.y1 + reach);
    let Some(o) = hit else {
        return false;
    };
    pdf_touch::peek_at(view, view.last_avail, s.x, o.reach, left);
    true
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
pub(crate) fn sync_menu(view: &mut View, ui: &egui::Ui, place: Place) {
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
        .and_then(|b| place.to_screen(view, sel.page, b))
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
pub(crate) fn draw_selection(view: &View, ui: &egui::Ui, p: &Palette, place: Place) {
    let Some(sel) = view.sel else {
        return;
    };
    let Some(glyphs) = view.glyphs(sel.page) else {
        return;
    };
    let (a, b) = (
        sel.a.min(sel.b),
        sel.a.max(sel.b).min(glyphs.len().saturating_sub(1)),
    );
    let color = p.accent.gamma_multiply(0.28);
    let painter = ui.painter();
    let fill = |b: (f32, f32, f32, f32)| {
        if let Some(r) = place.to_screen(view, sel.page, b) {
            painter.rect_filled(r, 2.0, color);
        }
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
                fill((x0, y0, x1, y1));
                Some((g.x0, g.y0, g.x1, g.y1))
            }
            None => Some((g.x0, g.y0, g.x1, g.y1)),
        };
    }
    if let Some((x0, y0, x1, y1)) = band {
        fill((x0, y0, x1, y1));
    }
}
