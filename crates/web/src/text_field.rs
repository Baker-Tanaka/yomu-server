//! 入力欄の共通部品（#117）。`egui::TextEdit` と同じ書き方で使い、指で操作する端末では canvas に描く代わりに、
//! HTML の `<input>`・`<textarea>` を同じ位置に重ねる。
//!
//! canvas に描いた欄は、egui が見えない `<input>` にフォーカスを移して文字を受け取る。iPhone の Safari では
//! これでキーボードが出ない・文字が入らないことがあり、長押しの「ペースト」も出ない。本物の欄なら、押した時点で
//! ブラウザーが自分でフォーカスを移すので、どの画面の欄も同じように入力できる。
//!
//! - 欄は書いた場所（`#[track_caller]`）で見分ける。上の部品が増減しても同じ欄のままで、フォーカスが外れない
//! - 文字はアプリの `String` が持つ。打った分は次の描画で取り込み、アプリが変えた分は欄に書き込む
//! - その描画で出さなかった欄は `end_frame` で取り除く

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use eframe::egui::{self, Id, Margin, Rect, Response};
use paper_reader_shared::chrome::overlay_insets;
use paper_reader_shared::text_field::{
    Sync, chars_from_utf16, should_reveal, sync, utf16_from_chars,
};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Event, HtmlElement, HtmlInputElement, HtmlTextAreaElement, KeyboardEvent};

use crate::dom;
use crate::search_input::{KEYCODE_COMPOSING, PARENT_ID};
use crate::theme;

/// 1 行の欄の高さ（指で押せる大きさ）
const FIELD_HEIGHT: f32 = 44.0;
/// 複数行の欄の 1 行の高さと、上下の余白（paper.css の .pane-textarea と合わせる）
const LINE_HEIGHT: f32 = 23.0;
const AREA_PADDING: f32 = 18.0;

/// 入力欄。使い方は `egui::TextEdit` と同じ（`ui.add(TextField::singleline(&mut text))`）。
#[must_use = "ui.add で画面に置いてください"]
pub struct TextField<'a> {
    text: &'a mut String,
    id: Id,
    hint: String,
    /// 複数行なら行数
    rows: Option<usize>,
    limit: Option<usize>,
    width: Option<f32>,
    margin: Option<Margin>,
    password: bool,
    code: bool,
    autocomplete: &'static str,
    /// スマホのキーボードを数字にする
    numeric: bool,
}

impl<'a> TextField<'a> {
    #[track_caller]
    fn new(text: &'a mut String, rows: Option<usize>) -> Self {
        let at = std::panic::Location::caller();
        Self {
            text,
            id: Id::unique(("text_field", at.file(), at.line(), at.column())),
            hint: String::new(),
            rows,
            limit: None,
            width: None,
            margin: None,
            password: false,
            code: false,
            autocomplete: "off",
            numeric: false,
        }
    }

    #[track_caller]
    pub fn singleline(text: &'a mut String) -> Self {
        Self::new(text, None)
    }

    #[track_caller]
    pub fn multiline(text: &'a mut String) -> Self {
        Self::new(text, Some(4))
    }

    pub fn id(self, id: Id) -> Self {
        Self { id, ..self }
    }

    /// 同じ場所から別の欄として出すとき（一覧ごとの検索欄など）
    pub fn id_salt(self, salt: impl std::hash::Hash + std::fmt::Debug) -> Self {
        let id = self.id.with(salt);
        Self { id, ..self }
    }

    pub fn hint_text(self, hint: impl Into<String>) -> Self {
        Self {
            hint: hint.into(),
            ..self
        }
    }

    pub fn char_limit(self, limit: usize) -> Self {
        Self {
            limit: Some(limit),
            ..self
        }
    }

    pub fn desired_width(self, width: f32) -> Self {
        Self {
            width: Some(width),
            ..self
        }
    }

    pub fn desired_rows(self, rows: usize) -> Self {
        Self {
            rows: Some(rows),
            ..self
        }
    }

    pub fn margin(self, margin: Margin) -> Self {
        Self {
            margin: Some(margin),
            ..self
        }
    }

    pub fn password(self, password: bool) -> Self {
        Self { password, ..self }
    }

    /// 等幅で、Tab も入れられる欄
    pub fn code_editor(self) -> Self {
        Self { code: true, ..self }
    }

    /// パスワードの自動入力の種類（HTML の autocomplete。指で操作する端末だけで効く）
    pub fn autocomplete(self, autocomplete: &'static str) -> Self {
        Self {
            autocomplete,
            ..self
        }
    }

    fn canvas_ui(self, ui: &mut egui::Ui) -> Response {
        let mut edit = match self.rows {
            Some(rows) => egui::TextEdit::multiline(self.text).desired_rows(rows),
            None => egui::TextEdit::singleline(self.text),
        }
        .id(self.id)
        .hint_text(self.hint)
        .password(self.password);
        if self.code {
            edit = edit.code_editor();
        }
        if let Some(limit) = self.limit {
            edit = edit.char_limit(limit);
        }
        if let Some(width) = self.width {
            edit = edit.desired_width(width);
        }
        if let Some(margin) = self.margin {
            edit = edit.margin(margin);
        }
        let resp = ui.add(edit);
        theme::keep_visible(ui, &resp);
        resp
    }

    fn html_ui(self, ui: &mut egui::Ui) -> Response {
        let scale = theme::text_scale().max(1.0);
        let height = match self.rows {
            Some(rows) => (rows.max(2) as f32 * LINE_HEIGHT + AREA_PADDING) * scale,
            None => FIELD_HEIGHT * scale,
        };
        let room = if ui.layout().main_wrap {
            ui.max_rect().width()
        } else {
            ui.available_width()
        };
        let width = if ui.layout().horizontal_justify() {
            room
        } else {
            self.width.unwrap_or(ui.spacing().text_edit_width).min(room)
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let mut resp = ui.interact(rect, self.id, egui::Sense::hover());
        FIELDS.with(|fields| {
            let mut fields = fields.borrow_mut();
            let field = match fields.entry(self.id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    match Field::create(ui.ctx(), &self) {
                        Ok(f) => e.insert(f),
                        Err(e) => {
                            log::error!("入力欄を作れません: {e}");
                            return;
                        }
                    }
                }
            };
            field.seen = true;
            let value = field.el.value();
            match sync(&value, self.text, field.edited.take()) {
                Sync::Keep => {}
                Sync::TakeField => {
                    *self.text = value;
                    resp.mark_changed();
                }
                Sync::PushText => field.el.set_value(self.text),
            }
            if let Some((a, b)) = field.select.take() {
                field.el.set_selection(self.text, a, b);
            }
            field.el.set_hint(&self.hint);

            let clip = ui.clip_rect();
            let focused = field.el.has_focus();
            if should_reveal(focused, field.was_focused, clip.height(), field.clip_h)
                && !clip.contains_rect(rect)
            {
                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                ui.ctx().request_repaint();
            }
            field.was_focused = focused;
            field.clip_h = clip.height();

            // メニューや別のモーダルが上に重なるあいだは、HTML の欄が手前に出てしまうので隠し、文字だけ描く
            let covered = egui::Popup::is_any_open(ui.ctx())
                || ui
                    .memory(|m| m.top_modal_layer())
                    .is_some_and(|top| top != ui.layer_id());
            let sides = |r: Rect| [r.left(), r.top(), r.right(), r.bottom()];
            let insets = match overlay_insets(sides(rect), sides(clip)) {
                _ if covered => None,
                // 入力中に隠すとフォーカスが外れてキーボードが閉じるので、見えないだけにして残す
                None if focused => Some([rect.height(), 0.0, 0.0, 0.0]),
                insets => insets,
            };
            if covered {
                paint_placeholder(ui, rect, self.text, &self.hint, self.password);
            }
            field.place(insets.map(|i| (rect, i)), ui.ctx().zoom_factor());
        });
        resp
    }
}

impl egui::Widget for TextField<'_> {
    fn ui(self, ui: &mut egui::Ui) -> Response {
        if touch_device() {
            self.html_ui(ui)
        } else {
            self.canvas_ui(ui)
        }
    }
}

/// 欄を隠しているあいだの下地。
fn paint_placeholder(ui: &egui::Ui, rect: Rect, text: &str, hint: &str, password: bool) {
    let p = theme::palette(ui.ctx());
    ui.painter().rect(
        rect,
        8.0,
        p.card,
        egui::Stroke::new(1.0, p.card_stroke),
        egui::StrokeKind::Inside,
    );
    let (shown, color) = match (text.is_empty(), password) {
        (true, _) => (hint.to_string(), p.weak),
        (false, true) => ("•".repeat(text.chars().count()), p.text),
        (false, false) => (text.to_string(), p.text),
    };
    ui.painter().with_clip_rect(rect.shrink(8.0)).text(
        rect.left_top() + egui::vec2(10.0, 12.0),
        egui::Align2::LEFT_TOP,
        shown,
        theme::body_font(theme::body()),
        color,
    );
}

/// 指で操作する端末か（iPhone・iPad・Android）。スマホの幅の画面も含める。
pub fn touch_device() -> bool {
    thread_local! {
        static COARSE: bool = web_sys::window()
            .and_then(|w| w.match_media("(pointer: coarse)").ok().flatten())
            .is_some_and(|m| m.matches());
    }
    COARSE.with(|c| *c) || dom::is_mobile()
}

/// 数の欄。PC では `DragValue`、指で操作する端末では数字のキーボードで打つ欄（範囲の外は端に丸める）。
pub fn number(
    ui: &mut egui::Ui,
    salt: &'static str,
    value: &mut i64,
    range: std::ops::RangeInclusive<i64>,
) {
    if !touch_device() {
        ui.add(egui::DragValue::new(value).range(range));
        return;
    }
    let id = Id::unique(("number_field", salt));
    // 打っている途中（空・範囲の外）の文字は、欄を離れるまでそのまま残す
    let focused = FIELDS.with(|f| f.borrow().get(&id).is_some_and(|f| f.el.has_focus()));
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .filter(|_| focused)
        .unwrap_or_else(|| value.to_string());
    let field = TextField {
        numeric: true,
        ..TextField::singleline(&mut text)
            .id(id)
            .char_limit(6)
            .desired_width(72.0)
    };
    if ui.add(field).changed()
        && let Ok(n) = text.trim().parse::<i64>()
    {
        *value = n.clamp(*range.start(), *range.end());
    }
    ui.data_mut(|d| d.insert_temp(id, text));
}

/// Enter で確定されたか（1 行の欄。変換の確定の Enter は含まない）。
pub fn submitted(ui: &egui::Ui, resp: &Response) -> bool {
    let html = FIELDS.with(|f| {
        f.borrow()
            .get(&resp.id)
            .is_some_and(|field| field.submitted.take())
    });
    html || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

/// 選択の範囲（文字の数）。HTML の欄が無ければ None。
pub fn selection(id: Id, text: &str) -> Option<(usize, usize)> {
    FIELDS.with(|f| f.borrow().get(&id).and_then(|f| f.el.selection(text)))
}

/// 次の描画で選択を置き、フォーカスを戻す。HTML の欄が無ければ false。
pub fn select(id: Id, from: usize, to: usize) -> bool {
    FIELDS.with(|f| {
        let fields = f.borrow();
        let Some(field) = fields.get(&id) else {
            return false;
        };
        field.select.set(Some((from, to)));
        let _ = field.el.html().focus();
        true
    })
}

/// 描画の最後に呼ぶ。この描画で出さなかった欄を取り除く。
pub fn end_frame() {
    // 取り除くとフォーカスが動いてイベントが起きるので、借用を返してから行う
    let gone: Vec<Field> = FIELDS.with(|f| {
        let mut fields = f.borrow_mut();
        let ids: Vec<Id> = fields
            .iter()
            .filter(|(_, f)| !f.seen)
            .map(|(id, _)| *id)
            .collect();
        for field in fields.values_mut() {
            field.seen = false;
        }
        ids.iter().filter_map(|id| fields.remove(id)).collect()
    });
    for field in gone {
        field.el.html().remove();
    }
}

// ───────────── HTML の欄 ─────────────

enum El {
    Input(HtmlInputElement),
    Area(HtmlTextAreaElement),
}

impl El {
    fn html(&self) -> &HtmlElement {
        match self {
            Self::Input(e) => e,
            Self::Area(e) => e,
        }
    }

    fn value(&self) -> String {
        match self {
            Self::Input(e) => e.value(),
            Self::Area(e) => e.value(),
        }
    }

    fn set_value(&self, v: &str) {
        match self {
            Self::Input(e) => e.set_value(v),
            Self::Area(e) => e.set_value(v),
        }
    }

    fn set_hint(&self, hint: &str) {
        let el = self.html();
        if el.get_attribute("placeholder").as_deref() != Some(hint) {
            let _ = el.set_attribute("placeholder", hint);
            let _ = el.set_attribute("aria-label", hint);
        }
    }

    fn has_focus(&self) -> bool {
        web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.active_element())
            .is_some_and(|a| a.is_same_node(Some(self.html())))
    }

    fn selection(&self, text: &str) -> Option<(usize, usize)> {
        let (a, b) = match self {
            Self::Input(e) => (e.selection_start().ok()??, e.selection_end().ok()??),
            Self::Area(e) => (e.selection_start().ok()??, e.selection_end().ok()??),
        };
        Some((chars_from_utf16(text, a), chars_from_utf16(text, b)))
    }

    fn set_selection(&self, text: &str, from: usize, to: usize) {
        let (a, b) = (utf16_from_chars(text, from), utf16_from_chars(text, to));
        let _ = match self {
            Self::Input(e) => e.set_selection_range(a, b),
            Self::Area(e) => e.set_selection_range(a, b),
        };
    }
}

/// 置いた位置・切り抜く量・canvas のずれ（どれも CSS px）
type Placed = (Rect, [f32; 4], egui::Vec2);

struct Field {
    el: El,
    /// 前の描画のあとに打たれた
    edited: Rc<Cell<bool>>,
    /// Enter が押された
    submitted: Rc<Cell<bool>>,
    /// 次の描画で置く選択
    select: Cell<Option<(usize, usize)>>,
    seen: bool,
    was_focused: bool,
    clip_h: f32,
    placed: Option<Placed>,
    /// 欄があるあいだ持っておくリスナー
    _listeners: Vec<Closure<dyn FnMut(Event)>>,
}

thread_local! {
    static FIELDS: RefCell<HashMap<Id, Field>> = RefCell::new(HashMap::new());
}

impl Field {
    fn create(ctx: &egui::Context, spec: &TextField<'_>) -> Result<Self, String> {
        let doc = web_sys::window()
            .and_then(|w| w.document())
            .ok_or("document が取得できません")?;
        let parent = doc
            .get_element_by_id(PARENT_ID)
            .ok_or("#explain-pane が見つかりません")?;
        let tag = if spec.rows.is_some() {
            "textarea"
        } else {
            "input"
        };
        let node = doc.create_element(tag).map_err(|_| "欄を作れません")?;
        let limit = spec.limit.and_then(|n| i32::try_from(n).ok());
        let el = match node.dyn_into::<HtmlInputElement>() {
            Ok(input) => {
                input.set_type(if spec.password { "password" } else { "text" });
                if let Some(n) = limit {
                    input.set_max_length(n);
                }
                El::Input(input)
            }
            Err(node) => {
                let area: HtmlTextAreaElement =
                    node.dyn_into().map_err(|_| "欄の種類が違います")?;
                if let Some(n) = limit {
                    area.set_max_length(n);
                }
                El::Area(area)
            }
        };
        let html = el.html();
        let class = match (spec.rows.is_some(), spec.code) {
            (true, true) => "pane-input pane-textarea pane-code",
            (true, false) => "pane-input pane-textarea",
            _ => "pane-input",
        };
        html.set_class_name(class);
        for (name, value) in [
            ("lang", "ja"),
            ("autocapitalize", "off"),
            ("autocorrect", "off"),
            ("spellcheck", "false"),
            ("autocomplete", spec.autocomplete),
        ] {
            let _ = html.set_attribute(name, value);
        }
        if spec.numeric {
            let _ = html.set_attribute("inputmode", "numeric");
        }
        if spec.rows.is_none() {
            let _ = html.set_attribute("enterkeyhint", "done");
        }
        el.set_value(spec.text);

        let edited = Rc::new(Cell::new(false));
        let submitted = Rc::new(Cell::new(false));
        let mut listeners = Vec::new();
        let mut listen = |name: &str, f: Box<dyn FnMut(Event)>| -> Result<(), String> {
            let c = Closure::wrap(f);
            html.add_event_listener_with_callback(name, c.as_ref().unchecked_ref())
                .map_err(|_| format!("{name} を購読できません"))?;
            listeners.push(c);
            Ok(())
        };
        {
            let (ctx, edited) = (ctx.clone(), edited.clone());
            listen(
                "input",
                Box::new(move |_| {
                    edited.set(true);
                    ctx.request_repaint();
                }),
            )?;
        }
        {
            let ctx = ctx.clone();
            listen(
                "focus",
                Box::new(move |_| {
                    // キーボードに隠れないよう、シートを全体まで上げる
                    dom::raise_sheet(dom::Sheet::Full);
                    ctx.request_repaint();
                }),
            )?;
        }
        {
            let (ctx, submitted, target) = (ctx.clone(), submitted.clone(), html.clone());
            let single = spec.rows.is_none();
            listen(
                "keydown",
                Box::new(move |ev: Event| {
                    let Some(key) = ev.dyn_ref::<KeyboardEvent>() else {
                        return;
                    };
                    if key.is_composing() || key.key_code() == KEYCODE_COMPOSING {
                        return;
                    }
                    match key.key().as_str() {
                        "Enter" if single => {
                            ev.prevent_default();
                            submitted.set(true);
                            let _ = target.blur();
                        }
                        "Escape" => {
                            let _ = target.blur();
                        }
                        _ => return,
                    }
                    ctx.request_repaint();
                }),
            )?;
        }
        // egui（document で指を離したのを見ている）に、この欄の上の操作を渡さない。
        // 渡すと canvas にフォーカスを取られ、キーボードが閉じることがある
        for name in ["pointerup", "touchmove", "touchend"] {
            listen(name, Box::new(|ev: Event| ev.stop_propagation()))?;
        }
        parent
            .append_child(html)
            .map_err(|_| "欄を追加できません")?;
        Ok(Self {
            el,
            edited,
            submitted,
            select: Cell::new(None),
            seen: true,
            was_focused: false,
            clip_h: 0.0,
            placed: None,
            _listeners: listeners,
        })
    }

    /// 位置を合わせる（None なら隠す）。変わったときだけ DOM を触る。
    fn place(&mut self, at: Option<(Rect, [f32; 4])>, zoom: f32) {
        let placed = at.map(|(rect, insets)| {
            let scaled = Rect::from_min_max(
                (rect.min.to_vec2() * zoom).to_pos2(),
                (rect.max.to_vec2() * zoom).to_pos2(),
            );
            (scaled, insets.map(|v| v * zoom), dom::canvas_offset())
        });
        // 作ったばかりの欄は CSS で隠れている
        if self.placed == placed {
            return;
        }
        self.placed = placed;
        let style = self.el.html().style();
        let Some((rect, insets, offset)) = placed else {
            let _ = style.set_property("display", "none");
            return;
        };
        dom::place_over_canvas(&style, rect, insets, offset);
    }
}
