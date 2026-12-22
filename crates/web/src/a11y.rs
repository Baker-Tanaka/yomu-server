//! 読み上げソフト（VoiceOver など）への対応。
//!
//! - お知らせ（`#sr-status`）: 解説の始まり・終わり・失敗、操作の結果を読み上げる。いつも動く
//! - 読み上げ用の表示: egui の画面（canvas）は読み上げソフトから中が見えないので、同じ部品を DOM に作って
//!   canvas の上に見えないまま重ねる。毎回の部品の木づくりに手間がかかるので、使う人が有効にしたときだけ作る
//!   （ページの最初の部品の `#sr-enable` か、設定の「表示」。この端末に覚える）
//!
//! 何を写すかは shared の a11y_mirror.rs が決める。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use eframe::egui;
use egui_a11y_bridge::{Bridge, Command, NodeInfo, Query};
use paper_reader_shared::a11y_mirror::{Item, Kind, Node, build};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Document, Element, Event, HtmlElement, KeyboardEvent};

use crate::keyboard::Dir;

const STATUS_ID: &str = "sr-status";
const ENABLE_ID: &str = "sr-enable";
const STORAGE_KEY: &str = "paper-reader.screen-reader";
const PDF_TEXT_ID: &str = "pdf-text";
const MIRROR_CLASS: &str = "egui-mirror";
const ID_ATTR: &str = "data-node";
/// egui の画面の変化を DOM に写す間隔
const SYNC_MS: i32 = 150;

/// canvas 1 つ分の写し。
struct Mirror {
    canvas_id: &'static str,
    ctx: egui::Context,
    bridge: Option<Bridge>,
    root: Option<HtmlElement>,
    frame: u64,
    items: Vec<Item>,
    els: HashMap<String, HtmlElement>,
}

thread_local! {
    static MIRRORS: RefCell<Vec<Mirror>> = const { RefCell::new(Vec::new()) };
    /// 読み上げ用の表示を使っているか（毎フレーム localStorage を読まない）
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static TIMER: Cell<bool> = const { Cell::new(false) };
    static LAST_STATUS: RefCell<String> = const { RefCell::new(String::new()) };
}

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

// ───────────── お知らせ ─────────────

/// 読み上げソフトに短い文を伝える（画面には出ない）。同じ文が続いたら何もしない。
pub fn announce(text: &str) {
    let changed = LAST_STATUS.with(|l| {
        let changed = *l.borrow() != text;
        if changed {
            *l.borrow_mut() = text.to_string();
        }
        changed
    });
    if changed && let Some(el) = document().and_then(|d| d.get_element_by_id(STATUS_ID)) {
        el.set_text_content(Some(text));
    }
}

// ───────────── 読み上げ用の表示 ─────────────

pub fn enabled() -> bool {
    crate::dom::load_bool(STORAGE_KEY, false)
}

pub fn set_enabled(on: bool) {
    crate::dom::save_bool(STORAGE_KEY, on);
    apply(on);
    announce(if on {
        "読み上げソフト用の表示を使います"
    } else {
        "読み上げソフト用の表示をやめました"
    });
}

/// egui の画面を登録する。`bridge` は、もう部品の木を取り出しているとき（?a11y=1）だけ渡す。
pub fn register(canvas_id: &'static str, ctx: &egui::Context, bridge: Option<Bridge>) {
    MIRRORS.with(|m| {
        m.borrow_mut().push(Mirror {
            canvas_id,
            ctx: ctx.clone(),
            bridge,
            root: None,
            frame: 0,
            items: Vec::new(),
            els: HashMap::new(),
        });
    });
    if enabled() {
        apply(true);
    } else {
        sync_enable_button(false);
    }
}

/// ページの最初の「読み上げソフト用の表示を使う」を押せるようにする。
pub fn init() -> Result<(), String> {
    let button = document()
        .and_then(|d| d.get_element_by_id(ENABLE_ID))
        .ok_or("#sr-enable が見つかりません")?;
    let on_click = Closure::<dyn FnMut()>::new(|| set_enabled(!enabled()));
    button
        .add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .map_err(|_| "click を購読できません")?;
    on_click.forget();
    Ok(())
}

fn sync_enable_button(on: bool) {
    if let Some(b) = document().and_then(|d| d.get_element_by_id(ENABLE_ID)) {
        b.set_text_content(Some(if on {
            "読み上げソフト用の表示をやめる"
        } else {
            "読み上げソフト用の表示を使う"
        }));
    }
}

/// 読み上げ用の表示を使っているか（描画の中で呼んでよい）。
pub fn active() -> bool {
    ACTIVE.get()
}

/// PDF の今のページの文字を読み上げられるようにする（PDF のページは絵なので、文字を別に置く）。
pub fn set_pdf_text(page: u32, text: &str) {
    let Some(doc) = document() else {
        return;
    };
    let el = doc.get_element_by_id(PDF_TEXT_ID).or_else(|| {
        let el = doc.create_element("div").ok()?;
        el.set_id(PDF_TEXT_ID);
        el.set_class_name("sr-only");
        let _ = el.set_attribute("role", "document");
        let _ = el.set_attribute("lang", "en");
        let _ = el.set_attribute("tabindex", "0");
        doc.get_element_by_id("paper-column")?
            .append_child(&el)
            .ok()?;
        Some(el)
    });
    if let Some(el) = el {
        let _ = el.set_attribute("aria-label", &format!("PDF の {page} ページの文字"));
        el.set_text_content(Some(text));
    }
}

fn apply(on: bool) {
    ACTIVE.set(on);
    if !on && let Some(el) = document().and_then(|d| d.get_element_by_id(PDF_TEXT_ID)) {
        el.remove();
    }
    sync_enable_button(on);
    MIRRORS.with(|m| {
        for mirror in m.borrow_mut().iter_mut() {
            mirror.apply(on);
        }
    });
    if on {
        start_timer();
    }
}

fn start_timer() {
    if TIMER.replace(true) {
        return;
    }
    let tick = Closure::<dyn FnMut()>::new(|| {
        MIRRORS.with(|m| {
            // DOM を変えた拍子に focus などが届いても、二重に借りない
            if let Ok(mut mirrors) = m.try_borrow_mut() {
                for mirror in mirrors.iter_mut() {
                    mirror.sync();
                }
            }
        });
    });
    if let Some(window) = web_sys::window() {
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            tick.as_ref().unchecked_ref(),
            SYNC_MS,
        );
    }
    tick.forget();
}

fn to_node(n: &NodeInfo) -> Node {
    Node {
        id: n.id.clone(),
        role: n.role.clone(),
        name: n.name.clone(),
        value: n.value.clone(),
        description: n.description.clone(),
        placeholder: n.placeholder.clone(),
        rect: n.rect,
        disabled: n.disabled,
        checked: n.checked,
        selected: n.selected,
        expanded: n.expanded,
        clickable: n.clickable,
    }
}

impl Mirror {
    fn canvas(&self) -> Option<HtmlElement> {
        document()?
            .get_element_by_id(self.canvas_id)?
            .dyn_into()
            .ok()
    }

    fn apply(&mut self, on: bool) {
        let Some(canvas) = self.canvas() else {
            return;
        };
        // 使っているあいだは、Tab で canvas ではなく読み上げ用の部品を回る
        canvas.set_tab_index(if on { -1 } else { 0 });
        if on {
            match &self.bridge {
                Some(_) => self.ctx.enable_accesskit(),
                None => self.bridge = Some(Bridge::install(&self.ctx)),
            }
            if self.root.is_none() {
                self.root = self.build_root(&canvas);
            }
            self.frame = 0;
            self.ctx.request_repaint();
        } else {
            if !crate::dom::a11y_requested() {
                self.ctx.disable_accesskit();
            }
            if let Some(root) = self.root.take() {
                root.remove();
            }
            self.items.clear();
            self.els.clear();
        }
    }

    fn build_root(&self, canvas: &HtmlElement) -> Option<HtmlElement> {
        let root: HtmlElement = document()?.create_element("div").ok()?.dyn_into().ok()?;
        root.set_class_name(MIRROR_CLASS);
        let _ = root.set_attribute("lang", "ja");
        let _ = root.set_attribute("role", "group");
        let _ = root.set_attribute(
            "aria-label",
            &canvas.get_attribute("aria-label").unwrap_or_default(),
        );
        let id = self.canvas_id;
        let on_event = Closure::<dyn FnMut(Event)>::new(move |ev: Event| on_mirror_event(id, &ev));
        for kind in ["click", "focusin", "keydown"] {
            let _ = root.add_event_listener_with_callback(kind, on_event.as_ref().unchecked_ref());
        }
        on_event.forget();
        // egui の見えない入力欄は canvas のすぐ次に置かれるので、その後ろに足す
        canvas.parent_element()?.append_child(&root).ok()?;
        Some(root)
    }

    fn sync(&mut self) {
        let (Some(root), Some(bridge), Some(canvas)) =
            (self.root.clone(), self.bridge.clone(), self.canvas())
        else {
            return;
        };
        let shown = canvas.offset_width() > 0;
        root.set_hidden(!shown);
        let frame = bridge.frame();
        if !shown || frame == self.frame {
            return;
        }
        self.frame = frame;
        let _ = root
            .style()
            .set_property("top", &format!("{}px", canvas.offset_top()));
        let nodes: Vec<Node> = bridge.snapshot().nodes.iter().map(to_node).collect();
        let items = build(&nodes);
        if items == self.items {
            return;
        }
        let Some(doc) = document() else {
            return;
        };
        let mut els = HashMap::with_capacity(items.len());
        let old: HashMap<&str, &Item> = self.items.iter().map(|i| (i.id.as_str(), i)).collect();
        // 並び順どおりに置く。同じ部品は作り直さない（フォーカスと読み上げの位置を保つ）
        let mut cursor = root.first_element_child();
        for item in &items {
            let kept = old
                .get(item.id.as_str())
                .filter(|o| o.kind == item.kind)
                .and_then(|_| self.els.get(&item.id).cloned());
            let Some(el) = kept.or_else(|| create(&doc, item)) else {
                continue;
            };
            if old.get(item.id.as_str()) != Some(&item) {
                update(&el, item);
            }
            if cursor.as_ref() == Some(el.unchecked_ref::<Element>()) {
                cursor = el.next_element_sibling();
            } else {
                let _ = root.insert_before(&el, cursor.as_ref().map(|c| c.unchecked_ref()));
            }
            els.insert(item.id.clone(), el);
        }
        for (id, el) in &self.els {
            if els.get(id) != Some(el) {
                el.remove();
            }
        }
        self.els = els;
        self.items = items;
    }

    fn act(&self, cmd: &Command) {
        if let Some(bridge) = &self.bridge {
            if let Err(e) = bridge.act(cmd) {
                log::warn!("読み上げ用の部品の操作を渡せません: {e}");
            }
            self.ctx.request_repaint();
        }
    }
}

fn create(doc: &Document, item: &Item) -> Option<HtmlElement> {
    let tag = if item.kind == Kind::Text {
        "p"
    } else {
        "button"
    };
    let el: HtmlElement = doc.create_element(tag).ok()?.dyn_into().ok()?;
    let _ = el.set_attribute(ID_ATTR, &item.id);
    if tag == "button" {
        let _ = el.set_attribute("type", "button");
    }
    if item.kind == Kind::CheckBox {
        let _ = el.set_attribute("role", "checkbox");
    }
    Some(el)
}

fn set_or_remove(el: &HtmlElement, name: &str, value: Option<bool>) {
    let _ = match value {
        Some(v) => el.set_attribute(name, if v { "true" } else { "false" }),
        None => el.remove_attribute(name),
    };
}

fn update(el: &HtmlElement, item: &Item) {
    let label = match item.kind {
        Kind::TextInput => format!("{}（押すと入力）", item.label),
        _ => item.label.clone(),
    };
    if el.text_content().as_deref() != Some(label.as_str()) {
        el.set_text_content(Some(&label));
    }
    set_or_remove(el, "aria-disabled", item.disabled.then_some(true));
    set_or_remove(el, "aria-expanded", item.expanded);
    if item.kind == Kind::CheckBox {
        set_or_remove(el, "aria-checked", Some(item.checked.unwrap_or(false)));
    } else {
        set_or_remove(el, "aria-current", item.selected.filter(|s| *s));
    }
    let style = el.style();
    for (name, v) in ["left", "top", "width", "height"].iter().zip(item.rect) {
        let _ = style.set_property(name, &format!("{v:.0}px"));
    }
}

fn by_id(id: &str) -> Query {
    Query {
        id: Some(id.to_string()),
        ..Query::default()
    }
}

fn on_mirror_event(canvas_id: &'static str, ev: &Event) {
    let node = ev
        .target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .and_then(|el| el.get_attribute(ID_ATTR));
    // egui や DOM の focus が続けて起きるので、借りたまま DOM に触らない
    let canvas = MIRRORS.with(|m| {
        let Ok(mirrors) = m.try_borrow() else {
            return None;
        };
        let mirror = mirrors.iter().find(|m| m.canvas_id == canvas_id)?;
        if ev.type_() == "keydown" {
            let escape = ev
                .dyn_ref::<KeyboardEvent>()
                .is_some_and(|k| k.key() == "Escape" && !k.is_composing());
            if escape {
                ev.prevent_default();
                mirror.act(&Command::Key {
                    key: "Escape".into(),
                    modifiers: Vec::new(),
                });
            }
            return None;
        }
        let id = node?;
        let item = mirror.items.iter().find(|i| i.id == id)?;
        if item.disabled || item.kind == Kind::Text {
            return None;
        }
        let target = by_id(&id);
        if ev.type_() == "focusin" {
            // 入力欄に egui のフォーカスを置くとキー入力を奪うので、押したときだけにする
            if item.kind != Kind::TextInput {
                mirror.act(&Command::Focus { target });
            }
            return None;
        }
        if item.kind == Kind::TextInput {
            mirror.act(&Command::Focus { target });
            return mirror.canvas();
        }
        mirror.act(&Command::Click { target });
        None
    });
    if let Some(canvas) = canvas {
        let _ = canvas.focus();
    }
}

/// 読み上げ用の表示を使っているとき、canvas（入力欄）で Tab を押したら、次（前）の読み上げ用の部品へ移る。
pub fn move_from_canvas(active: &Element, dir: Dir) -> bool {
    let Some(pane) = active.parent_element() else {
        return false;
    };
    let next = MIRRORS.with(|m| {
        let Ok(mirrors) = m.try_borrow() else {
            return None;
        };
        let mirror = mirrors.iter().find(|m| {
            m.root
                .as_ref()
                .is_some_and(|r| r.parent_element().as_ref() == Some(&pane))
        })?;
        let focused = mirror
            .bridge
            .as_ref()?
            .snapshot()
            .nodes
            .into_iter()
            .find(|n| n.focused)
            .map(|n| n.id);
        let controls: Vec<&Item> = mirror
            .items
            .iter()
            .filter(|i| i.kind != Kind::Text)
            .collect();
        let at = controls
            .iter()
            .position(|i| Some(&i.id) == focused.as_ref());
        let next = match (dir, at) {
            (Dir::Forward, Some(i)) => controls.get(i + 1),
            (Dir::Backward, Some(i)) => i.checked_sub(1).and_then(|i| controls.get(i)),
            (Dir::Forward, None) => controls.first(),
            (Dir::Backward, None) => controls.last(),
        };
        match next {
            Some(item) => mirror.els.get(&item.id).cloned().map(Ok),
            None => Some(Err(mirror.canvas_id)),
        }
    });
    match next {
        Some(Ok(el)) => {
            let _ = el.focus();
            true
        }
        Some(Err(canvas_id)) => {
            crate::keyboard::leave(canvas_id, dir);
            true
        }
        None => false,
    }
}
