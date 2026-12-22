//! キーボードだけで egui の画面（canvas）を使えるようにする。
//!
//! - Tab で最後（Shift+Tab で最初）の部品を過ぎたら、フォーカスを canvas の外の次の部品へ渡す
//!   （egui は中で一周するので、そのままだと外へ出られない。WCAG 2.1.2）
//! - キーボードで動いているあいだ、フォーカスのある部品に枠を描く（どの部品も同じ枠。WCAG 2.4.7）
//!   見えない所にあれば、見える位置までスクロールする
//!
//! 画面の最初と最後に見えない目印を置き、目印にフォーカスが来たら端まで来たと分かる。

use std::cell::Cell;
use std::rc::Rc;

use eframe::egui::{
    self, CornerRadius, FocusDirection, Id, LayerId, Order, Rect, Sense, Stroke, StrokeKind, Vec2,
    accesskit,
};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Document, Element, FocusEvent, HtmlElement, KeyboardEvent};

/// 部品と枠のすき間・枠の太さ（画面の px）
const RING_GAP: f32 = 2.0;
const RING_WIDTH: f32 = 2.0;
/// Tab を押してから canvas にフォーカスが来るまでに許す時間（ms）
const TAB_TO_FOCUS_MS: f64 = 200.0;
/// Tab で止まる部品
const TABBABLE: &str = "a[href], button, input, select, textarea, canvas, [tabindex]";

/// フォーカスの向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Forward,
    Backward,
}

thread_local! {
    /// DOM の部品の上で最後に押した Tab の向きと時刻
    static LAST_TAB: Cell<Option<(Dir, f64)>> = const { Cell::new(None) };
}

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

/// egui の画面 1 つ分（解説ペイン・PDF）の、キーボードの状態。
pub struct Keyboard {
    canvas_id: &'static str,
    /// 外から Tab で入ってきた（次の描画で端の部品にフォーカスを置く）
    enter: Rc<Cell<Option<Dir>>>,
    /// 最後の操作がキーボードか（マウス・指のあとは枠を出さない）
    active: bool,
    /// 前の描画でフォーカスがあった部品
    focused: Option<Id>,
}

impl Keyboard {
    /// `canvas_id` の canvas を監視する（canvas はもう DOM にあること）。
    pub fn new(ctx: &egui::Context, canvas_id: &'static str) -> Self {
        let enter = Rc::new(Cell::new(None));
        if let Some(canvas) = document().and_then(|d| d.get_element_by_id(canvas_id)) {
            watch_enter(ctx, &canvas, enter.clone());
        }
        Self {
            canvas_id,
            enter,
            active: false,
            focused: None,
        }
    }

    fn edges(&self) -> (Id, Id) {
        (
            Id::unique(("keyboard_first", self.canvas_id)),
            Id::unique(("keyboard_last", self.canvas_id)),
        )
    }

    /// 描画の最初に呼ぶ。
    pub fn begin(&mut self, ui: &egui::Ui) {
        let (first, last) = self.edges();
        ui.ctx().input(|i| {
            for event in &i.events {
                match event {
                    egui::Event::PointerButton { pressed: true, .. }
                    | egui::Event::Touch { .. } => self.active = false,
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        pressed: true,
                        ..
                    }
                    | egui::Event::AccessKitActionRequest(accesskit::ActionRequest {
                        action: accesskit::Action::Focus,
                        ..
                    }) => self.active = true,
                    _ => {}
                }
            }
        });
        if let Some(dir) = self.enter.take() {
            self.active = true;
            let (edge, direction) = match dir {
                Dir::Forward => (first, FocusDirection::Next),
                Dir::Backward => (last, FocusDirection::Previous),
            };
            ui.memory_mut(|m| {
                m.request_focus(edge);
                m.move_focus(direction);
            });
        }
        mark_edge(ui, first);
    }

    /// 描画の最後に呼ぶ。
    pub fn end(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let (first, last) = self.edges();
        mark_edge(ui, last);
        let (focused, via) = ctx.memory(|m| (m.focused(), m.focused_via()));
        let Some(id) = focused else {
            self.focused = None;
            return;
        };
        if id == first || id == last {
            let leaves = if id == last {
                (via == Some(FocusDirection::Next)).then_some(Dir::Forward)
            } else {
                (via == Some(FocusDirection::Previous)).then_some(Dir::Backward)
            };
            ctx.memory_mut(|m| m.surrender_focus(id));
            match (leaves, via) {
                (Some(dir), _) => leave(self.canvas_id, dir),
                // 端から中へ入る向きなら、隣の部品まで進める
                (None, Some(FocusDirection::Next)) => self.enter.set(Some(Dir::Forward)),
                (None, Some(FocusDirection::Previous)) => self.enter.set(Some(Dir::Backward)),
                // 矢印で目印に来たら、元の部品に戻す
                (None, _) => {
                    if let Some(prev) = self.focused {
                        ctx.memory_mut(|m| m.request_focus(prev));
                    }
                }
            }
            ctx.request_repaint();
            return;
        }
        let moved = self.focused != Some(id);
        self.focused = Some(id);
        // フォーカスがほかの所（本文・もう一方の canvas）へ移ったら、枠は残さない。
        // 読み上げ用の表示では DOM の部品にフォーカスがあるので、そのまま描く
        let here = ctx.input(|i| i.focused) || crate::a11y::active();
        if !self.active || !here {
            return;
        }
        let Some(resp) = ctx.read_response(id) else {
            return;
        };
        if moved && !resp.interact_rect.expand(0.5).contains_rect(resp.rect) {
            // 部品を描くときに、その部品のあるスクロールの領域が受け取る
            let target_node = id.accesskit_id();
            ctx.input_mut(|i| {
                i.events.push(egui::Event::AccessKitActionRequest(
                    accesskit::ActionRequest {
                        action: accesskit::Action::ScrollIntoView,
                        target_tree: accesskit::TreeId::ROOT,
                        target_node,
                        data: None,
                    },
                ));
            });
        }
        draw_ring(ctx, resp.interact_rect);
    }
}

fn mark_edge(ui: &egui::Ui, id: Id) {
    let rect = Rect::from_min_size(ui.max_rect().min, Vec2::splat(1.0));
    ui.interact(rect, id, Sense::focusable_noninteractive());
}

fn draw_ring(ctx: &egui::Context, rect: Rect) {
    if !rect.is_positive() {
        return;
    }
    let p = crate::theme::palette(ctx);
    // 画面の端の部品でも枠が切れないようにする
    let rect = rect
        .expand(RING_GAP)
        .intersect(ctx.content_rect().shrink(RING_WIDTH));
    ctx.layer_painter(LayerId::new(
        Order::Tooltip,
        Id::unique("keyboard_focus_ring"),
    ))
    .rect_stroke(
        rect,
        CornerRadius::same(9),
        Stroke::new(RING_WIDTH, p.accent),
        StrokeKind::Outside,
    );
}

/// egui の見えない入力欄（eframe の text agent）か。キー入力を受けるためのもので、Tab では止まらせない。
fn is_text_agent(el: &Element) -> bool {
    el.tag_name() == "INPUT"
        && el
            .previous_element_sibling()
            .is_some_and(|prev| prev.tag_name() == "CANVAS")
}

fn watch_enter(ctx: &egui::Context, canvas: &Element, enter: Rc<Cell<Option<Dir>>>) {
    let ctx = ctx.clone();
    let on_focus = Closure::<dyn FnMut(FocusEvent)>::new(move |ev: FocusEvent| {
        // 入力欄を抜けて egui が自分に戻しただけなら、部品の位置を変えない
        let from_agent = ev
            .related_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .is_some_and(|el| is_text_agent(&el));
        if let Some((dir, at)) = LAST_TAB.take()
            && !from_agent
            && js_sys::Date::now() - at < TAB_TO_FOCUS_MS
        {
            enter.set(Some(dir));
            ctx.request_repaint();
        }
    });
    let _ = canvas.add_event_listener_with_callback("focus", on_focus.as_ref().unchecked_ref());
    on_focus.forget();
}

/// ページ全体の Tab を見る（1 回だけ呼ぶ）。リスナーはページの寿命と同じなので、意図的に解放しない。
pub fn init() -> Result<(), String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let on_keydown = Closure::<dyn FnMut(KeyboardEvent)>::new(|ev: KeyboardEvent| {
        if ev.key() != "Tab" || ev.ctrl_key() || ev.meta_key() || ev.alt_key() {
            return;
        }
        let dir = if ev.shift_key() {
            Dir::Backward
        } else {
            Dir::Forward
        };
        let Some(active) = document().and_then(|d| d.active_element()) else {
            return;
        };
        if active.tag_name() == "CANVAS" || is_text_agent(&active) {
            // 読み上げ用の表示を使っているときは、canvas の中ではなく読み上げ用の部品を順に回る
            if crate::a11y::move_from_canvas(&active, dir) {
                ev.prevent_default();
                ev.stop_propagation();
            }
            return;
        }
        LAST_TAB.set(Some((dir, js_sys::Date::now())));
    });
    window
        .add_event_listener_with_callback_and_bool(
            "keydown",
            on_keydown.as_ref().unchecked_ref(),
            true,
        )
        .map_err(|_| "keydown を購読できません")?;
    on_keydown.forget();
    Ok(())
}

fn tabbable(el: &HtmlElement) -> bool {
    if el.tab_index() < 0 || el.has_attribute("disabled") || is_text_agent(el) {
        return false;
    }
    let r = el.get_bounding_client_rect();
    if r.width() < 1.0 || r.height() < 1.0 {
        return false;
    }
    web_sys::window()
        .and_then(|w| w.get_computed_style(el).ok().flatten())
        .and_then(|s| s.get_property_value("visibility").ok())
        .is_none_or(|v| v != "hidden")
}

/// `canvas_id` の次（前）にある部品へフォーカスを移す。最後まで来たら最初の部品へ回る。
pub fn leave(canvas_id: &str, dir: Dir) {
    let Some(doc) = document() else {
        return;
    };
    let Ok(all) = doc.query_selector_all(TABBABLE) else {
        return;
    };
    let els: Vec<HtmlElement> = (0..all.length())
        .filter_map(|i| all.item(i)?.dyn_into::<HtmlElement>().ok())
        .filter(|el| el.id() == canvas_id || tabbable(el))
        .collect();
    let Some(at) = els.iter().position(|el| el.id() == canvas_id) else {
        return;
    };
    let len = els.len();
    let next = match dir {
        Dir::Forward => (at + 1) % len,
        Dir::Backward => (at + len - 1) % len,
    };
    if next != at {
        LAST_TAB.set(Some((dir, js_sys::Date::now())));
        let _ = els[next].focus();
    }
}
