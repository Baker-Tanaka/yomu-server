//! PDF を指で動かす: egui の指の状態を shared の `pdf_gesture` に渡し、返ってきた動きを表示に当てる。
//!
//! 指の画面では egui のスクロールのドラッグを使わず、位置と慣性をここで決める（向きの固定と、読む表示の横の固定のため）。

use eframe::egui::{self, Pos2, Vec2};
use paper_reader_shared::pdf_gesture::{Gesture, Input, Move, Pinch, ease_out, snaps};
use paper_reader_shared::pdf_panels::{Step, swipe};
use paper_reader_shared::zoom::MAX_ZOOM;

use crate::pdf_reading::{self, Mode, clamp, geo, paper_fit, paper_geo};
use crate::pdf_state::View;

/// 表示を切り替える・大きさを変える動きの長さ（秒）
const ANIM_SECS: f64 = 0.22;
/// のぞいた横の位置を戻す速さ（1 秒あたり）
const PEEK_RATE: f32 = 14.0;

/// 紙面の倍率と位置を、なめらかに変える動き。
struct Anim {
    start: f64,
    from: (f32, Vec2),
    to: (f32, Vec2),
    /// 終わったら読む表示にする（そのときのスクロールの位置）
    read: Option<Vec2>,
}

#[derive(Default)]
pub(crate) struct Touch {
    pub gesture: Gesture,
    anim: Option<Anim>,
    /// 読む表示で、横にのぞいている量（px。右へずらすと正）と、戻る・移る先
    pub peek: f32,
    peek_to: Option<f32>,
    /// 開いてから指で動かしたか（動かしたあとは、勝手に表示を切り替えない）
    pub moved: bool,
    /// 最後のピンチの真ん中（表示の中の px）
    center: Vec2,
}

impl Touch {
    pub(crate) fn reset_peek(&mut self) {
        self.peek = 0.0;
        self.peek_to = None;
    }

    pub(crate) fn peek_to(&mut self, x: f32) {
        self.peek_to = Some(x);
    }

    /// 動きや慣性をやめる（別の場所へ移るとき）。
    pub(crate) fn stop(&mut self) {
        self.gesture.stop();
        self.anim = None;
        self.reset_peek();
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.anim.is_some()
    }
}

/// 指の動きを表示に当てる。ページを並べる前に毎フレーム呼ぶ。
/// `over_popup` は、指を置いた所に PDF の上の部品（目次など）があるか。
pub(crate) fn update(
    view: &mut View,
    ctx: &egui::Context,
    avail: Vec2,
    now: f64,
    over_popup: impl Fn(Pos2) -> bool,
) {
    animate(view, avail, now);
    settle_peek(view, ctx);
    if view.guide.is_some() {
        // ダブルタップの拡大（スライド）のあいだは pdf_guide.rs が指を見る
        view.touch.gesture = Gesture::default();
        return;
    }
    let input = read_input(view, ctx, now, over_popup);
    let step = view.touch.gesture.step(&input);
    if view.touch.gesture.is_held() && step != Move::None {
        view.touch.moved = true;
        view.touch.anim = None;
    }
    match step {
        Move::None => {}
        Move::Scroll(d) => scroll(view, avail, Vec2::new(d.0, d.1)),
        Move::Peek(d) => {
            let peek = view.touch.peek - d;
            view.touch.peek_to = None;
            view.touch.peek = clamp_peek(view, avail, peek);
        }
        Move::Pinch(p) => pinch(view, avail, p, now),
        Move::PinchEnd => finish_pinch(view, avail, now),
        Move::Lift(d) => {
            if pdf_reading::is_slideshow(view) && view.zoom <= 1.01 {
                turn_page(view, avail, (-d.0, -d.1), now);
            }
        }
    }
    if view.touch.gesture.is_active() || view.touch.anim.is_some() {
        ctx.request_repaint();
    }
}

fn read_input(
    view: &View,
    ctx: &egui::Context,
    now: f64,
    over_popup: impl Fn(Pos2) -> bool,
) -> Input {
    let (at, multi, touching) = ctx.input(|i| {
        (
            i.pointer.interact_pos(),
            i.multi_touch(),
            i.any_touches() || i.pointer.primary_down(),
        )
    });
    let min = view.last_inner.min;
    let rel = |p: Pos2| (p.x - min.x, p.y - min.y);
    // 道具の行や、上に出ている部品から始めた動きでは動かさない
    let outside = !view.touch.gesture.is_held()
        && at.is_some_and(|p| !view.last_inner.contains(p) || over_popup(p));
    Input {
        time: now * 1000.0,
        at: at.filter(|_| touching).map(rel),
        pinch: multi.map(|m| Pinch {
            center: rel(m.center_pos),
            zoom: m.zoom_delta,
            pan: (m.translation_delta.x, m.translation_delta.y),
        }),
        touching,
        reading: view.reading_view.is_reading(),
        blocked: view.touch_selecting || (touching && outside),
    }
}

fn move_to(view: &mut View, offset: Vec2) {
    view.last_offset = offset;
    view.jump(offset);
}

fn scroll(view: &mut View, avail: Vec2, d: Vec2) {
    if view.touch.peek != 0.0 && d != Vec2::ZERO {
        // 縦に読み始めたら、のぞいていた列の外から戻る
        view.touch.peek_to = Some(0.0);
    }
    let from = view.last_offset;
    let to = clamp(from + d, geo(view, avail).content, avail);
    if to == from && d != Vec2::ZERO {
        // 端に着いた
        view.touch.gesture.stop();
        return;
    }
    move_to(view, to);
}

fn pinch(view: &mut View, avail: Vec2, p: Pinch, now: f64) {
    let (center, pan) = (Vec2::from(p.center), Vec2::from(p.pan));
    view.touch.center = center;
    let before = center - pan;
    if view.reading_view.is_reading() {
        let Some(l) = pdf_reading::to_paper(view, avail, before) else {
            return;
        };
        view.set_zoom_unsaved(l.zoom, now);
        view.last_offset = l.offset;
    }
    let old = geo(view, avail);
    let zoom = (view.zoom * p.zoom).clamp(1.0, MAX_ZOOM as f32);
    view.set_zoom(zoom, now);
    let new = geo(view, avail);
    // 指の下にあった所が、新しい真ん中の下に来るように
    let at = (view.last_offset + before - Vec2::new(old.left, 0.0)) / old.scale;
    let to = at * new.scale + Vec2::new(new.left, 0.0) - center;
    move_to(view, clamp(to, new.content, avail));
}

/// 列の幅の近くで離したら、読む表示に吸い付ける。
fn finish_pinch(view: &mut View, avail: Vec2, now: f64) {
    let Some(layout) = view.reading_view.layout() else {
        return;
    };
    let scale = geo(view, avail).scale;
    if !view.reading_view.is_reading() && snaps(scale, pdf_reading::reading_scale(layout, avail)) {
        let at = view.touch.center;
        start_reading(view, avail, at, now);
    }
}

/// 紙面と読む表示を切り替える。`at`（表示の中の px）の下は動かさない。
pub(crate) fn toggle(view: &mut View, avail: Vec2, at: Vec2, now: f64) {
    view.touch.gesture.stop();
    view.touch.moved = true;
    if view.reading_view.is_reading() {
        start_paper(view, avail, at, now);
    } else {
        start_reading(view, avail, at, now);
    }
}

fn start_reading(view: &mut View, avail: Vec2, at: Vec2, now: f64) {
    let Some((landing, read)) = pdf_reading::toward_reading(view, avail, at) else {
        return;
    };
    run(view, now, (landing.zoom, landing.offset), Some(read));
}

fn start_paper(view: &mut View, avail: Vec2, at: Vec2, now: f64) {
    let Some(l) = pdf_reading::to_paper(view, avail, at) else {
        return;
    };
    view.set_zoom_unsaved(l.zoom, now);
    move_to(view, l.offset);
    let from = paper_geo(view, avail, paper_fit(view, avail) * view.zoom);
    let to = paper_geo(view, avail, paper_fit(view, avail));
    let y = (l.offset.y + at.y) / from.scale * to.scale - at.y;
    let offset = clamp(Vec2::new(0.0, y), to.content, avail);
    run(view, now, (1.0, offset), None);
}

fn run(view: &mut View, now: f64, to: (f32, Vec2), read: Option<Vec2>) {
    let start = if crate::pdf_guide::reduced_motion() {
        f64::MIN
    } else {
        now
    };
    view.touch.anim = Some(Anim {
        start,
        from: (view.zoom, view.last_offset),
        to,
        read,
    });
}

fn animate(view: &mut View, avail: Vec2, now: f64) {
    let Some(a) = view.touch.anim.take() else {
        return;
    };
    let t = ((now - a.start) / ANIM_SECS).clamp(0.0, 1.0) as f32;
    if t >= 1.0
        && let Some(read) = a.read
    {
        view.reading_view.set_mode(Mode::Read);
        view.set_zoom_unsaved(1.0, now);
        move_to(view, read);
        return;
    }
    // 倍率と位置を同じ割合で動かすと、画面の中の点はまっすぐ動く
    let k = ease_out(t);
    view.set_zoom_unsaved(a.from.0 + (a.to.0 - a.from.0) * k, now);
    let offset = a.from.1 + (a.to.1 - a.from.1) * k;
    move_to(view, clamp(offset, geo(view, avail).content, avail));
    if t < 1.0 {
        view.touch.anim = Some(a);
    }
}

/// 横にのぞける範囲に収める（画面の真ん中のページの、紙の端まで）。
fn clamp_peek(view: &View, avail: Vec2, peek: f32) -> f32 {
    if !view.reading_view.can_peek() {
        return 0.0;
    }
    let g = geo(view, avail);
    let base = g.left - view.touch.peek;
    let y = (view.last_offset.y + avail.y / 2.0) / g.scale;
    let Some(s) = view.layout().slice_at(y) else {
        return 0.0;
    };
    let width = view.pages[s.page].width;
    let left = base + s.x * g.scale;
    let right = base + (s.x + width * s.k) * g.scale;
    peek.clamp((avail.x - right).min(0.0), (-left).max(0.0))
}

/// 余白の印を押したとき、`reach`（ページの x）が画面に入るまでずらす。
pub(crate) fn peek_at(view: &mut View, avail: Vec2, slice_x: f32, reach: f32, left: bool) {
    const EDGE: f32 = 10.0;
    let g = geo(view, avail);
    let at = g.left - view.touch.peek + (slice_x + reach) * g.scale;
    let peek = if left { EDGE - at } else { avail.x - EDGE - at };
    let peek = clamp_peek(view, avail, peek);
    view.touch.peek_to(peek);
}

fn settle_peek(view: &mut View, ctx: &egui::Context) {
    let Some(to) = view.touch.peek_to else {
        return;
    };
    let dt = ctx.input(|i| i.stable_dt).min(0.1);
    let rest = (view.touch.peek - to) * (-PEEK_RATE * dt).exp();
    if rest.abs() < 0.5 || crate::pdf_guide::reduced_motion() {
        view.touch.peek = to;
        view.touch.peek_to = None;
    } else {
        view.touch.peek = to + rest;
    }
    ctx.request_repaint();
}

/// 横にしたスライド: 払ったら 1 枚めくり、足りなければ今のページに戻す。
fn turn_page(view: &mut View, avail: Vec2, d: (f32, f32), now: f64) {
    view.touch.gesture.stop();
    let last = view.pages.len().saturating_sub(1);
    let g = geo(view, avail);
    // 動かし始める前に見ていたページ（動いた分を戻した、画面の真ん中）
    let y = (view.last_offset.y + d.1 + avail.y / 2.0) / g.scale;
    let page = view.paper.slice_at(y).map_or(0, |s| s.page);
    let page = match swipe(d.0, d.1) {
        Some(Step::Next) => (page + 1).min(last),
        Some(Step::Prev) => page.saturating_sub(1),
        None => page,
    };
    let Some(s) = view.paper.slices.get(page) else {
        return;
    };
    let middle = (s.top + s.height() / 2.0) * g.scale;
    let offset = clamp(Vec2::new(0.0, middle - avail.y / 2.0), g.content, avail);
    let zoom = view.zoom;
    run(view, now, (zoom, offset), None);
}
