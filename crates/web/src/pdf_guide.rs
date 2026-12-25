//! PDF のダブルタップの拡大（#114）。本文の列が決まらない PDF（スライド・スキャンなど）で使う: 指で PDF を読むとき、ダブルタップした所の段（スライドは左右の半分）を画面の幅に
//! 合わせ、払うと読む順に次の位置（左上 → 左下 → 右上 → 右下 → 次のページ）へ移る。もう一度のダブルタップで元に戻す。
//! 位置の計算は shared の pdf_panels.rs。ここは表示の状態（今の位置・指の動き・移る動き）だけを持つ。
//!
//! 拡大しているあいだは指のドラッグでスクロールしない。2 本指・＋−などで拡大率を変えたら、この読み方をやめて
//! ふつうの拡大に戻る。

use std::rc::Rc;

use eframe::egui::{self, Vec2};
use paper_reader_shared::pdf_panels::{
    Panel, Step, Stop, advance, first_stop, landing, last_stop, panel_scale, panels, swipe,
};

use crate::pdf_reading::{Mode, paper_fit, paper_geo};
use crate::pdf_state::{PageText, Point, View};

/// 読む枠の上に空ける余白（px）
const TOP_PAD: f32 = 10.0;
/// 次の位置へ移る動きの長さ（秒）
const MOVE_SECS: f64 = 0.22;

/// 次の描画でする操作（ページの文字が届くまで待つことがある）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ask {
    /// ページ（0 から）の点 (x, y) を読み始める
    Start {
        page: usize,
        x: f32,
        y: f32,
    },
    Move(Step),
    /// 元の拡大率に戻す
    Leave,
}

/// 読んでいる位置。
pub(crate) struct Guide {
    page: usize,
    at: Stop,
    /// 始める前の拡大率（やめたら戻す）
    before: f32,
    /// 今の位置を当てはめた画面の大きさ（変わったら当てはめ直す）
    view: Vec2,
    /// 今の位置のスクロールの位置
    target: Vec2,
    /// 移る動き（始まりのスクロールの位置, 始めた時刻）
    moving: Option<(Vec2, f64)>,
    /// 最初・最後の位置か（道具の行の「前」「次」を押せなくする）
    pub at_start: bool,
    pub at_end: bool,
}

/// 指の動き。
#[derive(Default)]
pub(crate) struct Finger {
    /// 置いた所と、最後の位置
    drag: Option<(egui::Pos2, egui::Pos2)>,
    /// 2 本指・長押しになったので、離すまで払う動きとみなさない
    ignore: bool,
}

/// 最後に求めた枠（ページ, 画面の幅, 枠）。動いているあいだ毎フレーム求め直さない
pub(crate) type PanelCache = Option<(usize, f32, Rc<Vec<Panel>>)>;

/// ページの枠。文字がまだ届いていなければ頼んで None。
fn page_panels(view: &mut View, page: usize, view_w: f32) -> Option<Rc<Vec<Panel>>> {
    if let Some((p, w, list)) = &view.guide_panels
        && *p == page
        && *w == view_w
    {
        return Some(list.clone());
    }
    let size = *view.pages.get(page)?;
    view.ensure_text(page);
    let list = Rc::new(match &view.text[page] {
        PageText::Ready(glyphs) => panels(glyphs, &view.images[page], size, view_w),
        PageText::Failed => panels(&[], &[], size, view_w),
        _ => return None,
    });
    view.guide_panels = Some((page, view_w, list.clone()));
    Some(list)
}

/// 位置の計算に使う画面の大きさ（上下の余白を除く）。
fn usable(avail: Vec2) -> (f32, f32) {
    (avail.x, (avail.y - 2.0 * TOP_PAD).max(1.0))
}

/// 頼まれた操作をし、画面の大きさが変わっていれば当てはめ直し、動きを進める。ページを並べる前に毎フレーム呼ぶ。
pub(crate) fn update(view: &mut View, ctx: &egui::Context, avail: Vec2, now: f64) {
    // 目次・付箋・リンクで移るときは、ふつうの拡大に戻してから移る
    if view.guide.is_some() && (view.scroll_to_page.is_some() || view.scroll_to_point.is_some()) {
        restore_zoom(view, now);
        view.guide_ask = None;
    }
    if let Some(ask) = view.guide_ask
        && run(view, ask, avail, now)
    {
        view.guide_ask = None;
    }
    let Some(guide) = &view.guide else {
        return;
    };
    let resized = guide.view != avail;
    let moving = guide.moving;
    if !resized && moving.is_none() {
        return;
    }
    let Some(target) = place(view, avail, now) else {
        return;
    };
    let offset = match moving {
        Some((from, start)) => {
            let t = ((now - start) / MOVE_SECS).clamp(0.0, 1.0) as f32;
            if t >= 1.0
                && let Some(g) = &mut view.guide
            {
                g.moving = None;
            }
            // 終わりに向けてゆっくり止まる
            from + (target - from) * (1.0 - (1.0 - t).powi(3))
        }
        None => target,
    };
    view.jump(offset);
    ctx.request_repaint();
}

/// 操作をする。ページの文字を待つなら false。
fn run(view: &mut View, ask: Ask, avail: Vec2, now: f64) -> bool {
    let size = usable(avail);
    let (page, at) = match ask {
        Ask::Leave => {
            if let Some((page, top)) = view.guide.as_ref().map(|g| (g.page, g.at.1)) {
                restore_zoom(view, now);
                view.scroll_to_point = Some(Point {
                    page: page as u32 + 1,
                    x: None,
                    y: top,
                });
            }
            return true;
        }
        Ask::Start { page, x, y } => {
            let Some(list) = page_panels(view, page, avail.x) else {
                return false;
            };
            let Some(at) = landing(&list, x, y, size) else {
                return true;
            };
            (page, at)
        }
        Ask::Move(step) => {
            let Some((page, at)) = view.guide.as_ref().map(|g| (g.page, g.at)) else {
                return true;
            };
            let Some(list) = page_panels(view, page, avail.x) else {
                return false;
            };
            if let Some(at) = advance(&list, at, step, size) {
                (page, at)
            } else {
                let next = match step {
                    Step::Next => Some(page + 1).filter(|p| *p < view.pages.len()),
                    Step::Prev => page.checked_sub(1),
                };
                let Some(next) = next else {
                    // 端なら、指に付いて動いた分だけ戻す
                    go(view, page, at, now);
                    return true;
                };
                let Some(list) = page_panels(view, next, avail.x) else {
                    return false;
                };
                let at = match step {
                    Step::Next => first_stop(&list),
                    Step::Prev => last_stop(&list, size),
                };
                let Some(at) = at else {
                    return true;
                };
                (next, at)
            }
        }
    };
    go(view, page, at, now);
    let last = view.pages.len().saturating_sub(1);
    let ends = page_panels(view, page, avail.x).map(|list| {
        (
            page == 0 && advance(&list, at, Step::Prev, size).is_none(),
            page == last && advance(&list, at, Step::Next, size).is_none(),
        )
    });
    if let (Some(g), Some((start, end))) = (&mut view.guide, ends) {
        g.at_start = start;
        g.at_end = end;
    }
    // 次に払ったとき待たせないよう、隣のページの文字も頼んでおく
    for i in [page + 1, page.wrapping_sub(1)] {
        if i <= last {
            view.ensure_text(i);
        }
    }
    true
}

/// 位置を変え、今のスクロールの位置からの動きを始める。
fn go(view: &mut View, page: usize, at: Stop, now: f64) {
    view.reading_view.set_mode(Mode::Paper);
    let from = view.last_offset;
    let (before, size) = view
        .guide
        .as_ref()
        .map_or((view.zoom, Vec2::ZERO), |g| (g.before, g.view));
    view.guide = Some(Guide {
        page,
        at,
        before,
        view: size,
        target: from,
        moving: Some((from, if reduced_motion() { f64::MIN } else { now })),
        at_start: false,
        at_end: false,
    });
}

/// 今の位置の枠に拡大率を合わせ、スクロールの位置を返す。
fn place(view: &mut View, avail: Vec2, now: f64) -> Option<Vec2> {
    let (page, (i, top)) = view.guide.as_ref().map(|g| (g.page, g.at))?;
    let list = page_panels(view, page, avail.x)?;
    // 画面の幅が変わって分け方が変わったら、いちばん近い枠に
    let panel = list.get(i).or(list.last())?;
    let fit = paper_fit(view, avail);
    let zoom = panel_scale(panel, avail.x) / fit;
    let old_scale = view.last_scale;
    view.set_zoom_unsaved(zoom, now);
    let scale = fit * view.zoom;
    let g = paper_geo(view, avail, scale);
    let s = view.paper.slices.get(page)?;
    let x = g.left + (s.x + (panel.x0 + panel.x1) / 2.0) * scale - avail.x / 2.0;
    let y = (s.top + top) * scale - TOP_PAD;
    let target = crate::pdf_reading::clamp(Vec2::new(x, y), g.content, avail);
    if let Some(g) = &mut view.guide {
        g.view = avail;
        g.target = target;
        // 拡大率が変わるときは、前の倍率での位置からは動かせないので、すぐに移る
        if (old_scale - scale).abs() > 1e-3 {
            g.moving = g.moving.map(|(from, _)| (from, f64::MIN));
        }
    }
    Some(target)
}

/// 指を離しているあいだ保つスクロールの位置（払った勢いで egui が流し続けないように）。
pub(crate) fn pinned(view: &View) -> Option<Vec2> {
    view.guide
        .as_ref()
        .filter(|_| view.finger.drag.is_none())
        .map(|g| g.target)
}

/// この読み方をやめ、始める前の拡大率に戻す。
fn restore_zoom(view: &mut View, now: f64) {
    if let Some(guide) = view.guide.take() {
        view.set_zoom_unsaved(guide.before, now);
    }
}

/// 指の動きを見る: 払ったら次・前へ。払っているあいだは指に付いて動かす。
/// `over_popup` は、指を置いた所に PDF の上の部品（目次など）があるか。
pub(crate) fn follow_finger(
    view: &mut View,
    ctx: &egui::Context,
    over_popup: impl Fn(egui::Pos2) -> bool,
) {
    let (down, at, multi) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
            i.multi_touch().is_some(),
        )
    });
    // ホイール・トラックパッドで動かしたら、その大きさのままふつうのスクロールにする
    if ctx.input(|i| i.smooth_scroll_delta() != Vec2::ZERO) {
        view.guide = None;
    }
    if view.guide.is_none() {
        view.finger = Finger::default();
        return;
    }
    if !down {
        // 離したフレームの位置は使わない（eframe がずらして報告することがある）
        let finger = std::mem::take(&mut view.finger);
        if let Some((from, to)) = finger.drag
            && !finger.ignore
        {
            let d = to - from;
            if let Some(step) = swipe(d.x, d.y) {
                view.guide_ask = Some(Ask::Move(step));
            } else if d != Vec2::ZERO {
                settle(view, ctx);
            }
            ctx.request_repaint();
        }
        return;
    }
    if multi || view.touch_selecting {
        if view.finger.drag.is_some() && !view.finger.ignore {
            settle(view, ctx);
        }
        view.finger.ignore = true;
        return;
    }
    let Some(at) = at else {
        return;
    };
    match view.finger.drag {
        None => {
            if !view.last_inner.contains(at) || over_popup(at) {
                view.finger.ignore = true;
            }
            view.finger.drag = Some((at, at));
        }
        Some((from, last)) if !view.finger.ignore && at != last => {
            view.finger.drag = Some((from, at));
            // 指の動きの主な向きにだけ付いて動く
            let d = last - at;
            let total = from - at;
            let d = if total.x.abs() >= total.y.abs() {
                Vec2::new(d.x, 0.0)
            } else {
                Vec2::new(0.0, d.y)
            };
            view.jump((view.last_offset + d).max(Vec2::ZERO));
        }
        _ => {}
    }
}

/// 指に付いて動いた分を、今の位置に戻す。
fn settle(view: &mut View, ctx: &egui::Context) {
    let from = view.last_offset;
    let now = ctx.input(|i| i.time);
    if let Some(g) = &mut view.guide {
        g.moving = Some((from, now));
    }
    ctx.request_repaint();
}

pub(crate) fn reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
}
