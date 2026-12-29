//! PC の画面の枠: 上の共通ヘッダー（#app-header）と、画面の端に固定したアイコンバー（#app-ribbon）。DOM で作る。
//!
//! - 読む画面と論文ライブラリで同じ場所に出す（ペインの境界を動かしても動かない）。アイコンバーは左右を選べる
//! - 押されたボタンはためておき、解説ペイン（egui）が次の描画で `take_actions` で受け取って処理する
//! - 表示の中身は egui が毎フレーム `sync` で渡し、前と変わったところだけ DOM を書き換える
//! - スマホでは出さない（シートの見出しと下のタブのまま）
//! - 論文（HTML）の文字の大きさ（#71）もここで持つ（#paper の CSS 変数 --paper-font-scale）

use std::cell::RefCell;

use eframe::egui;
use paper_reader_shared::chrome::{HeaderModel, RibbonSide, parse_font_scale, step_font_scale};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Document, Element, Event, HtmlElement};

const HEADER_ID: &str = "app-header";
const RIBBON_ID: &str = "app-ribbon";
/// 枠を出しているあいだ body に付ける（paper.css が本体を枠の内側に寄せる）
const VISIBLE_CLASS: &str = "chrome";
const RIGHT_CLASS: &str = "ribbon-right";
const SIDE_KEY: &str = "paper-reader.ribbon-side";
const FONT_KEY: &str = "paper-reader.paper-font-scale";
const PANE_FONT_KEY: &str = "paper-reader.pane-font-scale";
const ACTION_ATTR: &str = "data-action";

/// 枠のボタン。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    Search,
    Library,
    Palette,
    Feedback,
    Theme,
    Settings,
    FontDown,
    FontUp,
    FontReset,
    Bookmark,
    Share,
    Llm,
    Back,
    Trail,
    Translate,
}

impl ChromeAction {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "search" => Self::Search,
            "library" => Self::Library,
            "palette" => Self::Palette,
            "feedback" => Self::Feedback,
            "theme" => Self::Theme,
            "settings" => Self::Settings,
            "font-down" => Self::FontDown,
            "font-up" => Self::FontUp,
            "font-reset" => Self::FontReset,
            "bookmark" => Self::Bookmark,
            "share" => Self::Share,
            "llm" => Self::Llm,
            "back" => Self::Back,
            "trail" => Self::Trail,
            "translate" => Self::Translate,
            _ => return None,
        })
    }
}

/// LLM の状態の色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmLevel {
    Checking,
    Ok,
    Error,
}

/// 枠に出すもの（egui が毎フレーム作る。前と同じなら DOM は触らない）。
#[derive(Debug, Clone, PartialEq)]
pub struct ChromeView {
    pub visible: bool,
    pub title: String,
    pub model: HeaderModel,
    pub bookmark_set: bool,
    /// 本文に重ねる対訳がオンか
    pub translating: bool,
    pub llm: (LlmLevel, String, String),
    pub search_active: bool,
    pub library_active: bool,
    pub palette: bool,
    pub feedback: bool,
    pub theme_icon: &'static str,
    pub theme_tip: &'static str,
    /// 読み進めた道すじ（#72）: 戻れる先の論文の題名と、木の論文の数
    pub back_title: Option<String>,
    pub trail_count: usize,
}

/// 解説ペインを描き直させる（DOM のボタンから）。
pub fn repaint() {
    CTX.with(|c| {
        if let Some(ctx) = c.borrow().as_ref() {
            ctx.request_repaint();
        }
    });
}

thread_local! {
    static ACTIONS: RefCell<Vec<ChromeAction>> = const { RefCell::new(Vec::new()) };
    static LAST: RefCell<Option<ChromeView>> = const { RefCell::new(None) };
    static CTX: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
}

const HEADER_HTML: &str = r#"
<div class="chrome-brand"><span class="chrome-logo">読</span><b>Yomu</b></div>
<button type="button" data-action="back" id="chrome-back" hidden>←</button>
<div class="chrome-title" id="chrome-title"></div>
<div class="chrome-tools">
  <span class="chrome-font" id="chrome-font" hidden>
    <button type="button" data-action="font-down" title="論文の文字を小さく" aria-label="論文の文字を小さく">A−</button>
    <button type="button" data-action="font-reset" id="chrome-font-level" title="論文の文字の大きさ（押すと既定に戻す）">100%</button>
    <button type="button" data-action="font-up" title="論文の文字を大きく" aria-label="論文の文字を大きく">A＋</button>
  </span>
  <button type="button" data-action="translate" id="chrome-translate" hidden title="対訳: 本文の段落にカーソルを合わせると訳が出ます">対訳</button>
  <button type="button" data-action="trail" id="chrome-trail" hidden title="読み進めた道すじ" aria-label="読み進めた道すじ"><span class="ph" aria-hidden="true">&#xE39C;</span></button>
  <button type="button" data-action="bookmark" id="chrome-bookmark" hidden><span class="ph" aria-hidden="true">&#xE3E2;</span></button>
  <button type="button" data-action="share" id="chrome-share" hidden title="共有（リンクをコピー）" aria-label="共有（リンクをコピー）"><span class="ph" aria-hidden="true">&#xE2E2;</span></button>
  <button type="button" data-action="llm" id="chrome-llm" class="chrome-llm"><i></i><span>確認中</span></button>
</div>
"#;

const RIBBON_HTML: &str = r#"
<div class="chrome-ribbon-top">
  <button type="button" data-action="search" id="ribbon-search" title="論文を開く（URL・arXiv ID。キーワードは論文ライブラリで探します）・後で読む・PDF" aria-label="論文を開く"><span class="ph" aria-hidden="true">&#xE0E6;</span></button>
  <button type="button" data-action="library" id="ribbon-library" title="論文ライブラリ（探す・後で読む・Sheaf）" aria-label="論文ライブラリ"><span class="ph" aria-hidden="true">&#xE758;</span></button>
  <button type="button" data-action="palette" id="ribbon-palette" title="コマンドパレット（⌘K / Ctrl+K）: 操作・節・論文を文字で絞り込んで実行" aria-label="コマンドパレット"><span class="ph" aria-hidden="true">&#xE2D8;</span></button>
  <button type="button" data-action="feedback" id="ribbon-feedback" hidden title="不具合・要望を書く（自分のアカウントで Issue にします）" aria-label="不具合・要望を書く"><span class="ph" aria-hidden="true">&#xE16C;</span></button>
</div>
<div class="chrome-ribbon-bottom">
  <button type="button" data-action="theme" id="ribbon-theme">&#xE18C;</button>
  <button type="button" data-action="settings" title="設定" aria-label="設定"><span class="ph" aria-hidden="true">&#xE272;</span></button>
</div>
"#;

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

fn by_id(id: &str) -> Option<HtmlElement> {
    document()?.get_element_by_id(id)?.dyn_into().ok()
}

fn load(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

fn save(key: &str, value: &str) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(key, value);
    }
}

/// 枠を作り、押されたボタンを受け取れるようにする。保存したアイコンバーの位置と文字の大きさも当てる。
pub fn init(ctx: &egui::Context) -> Result<(), String> {
    let doc = document().ok_or("document が取得できません")?;
    let body = doc.body().ok_or("body がありません")?;
    CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
    for (id, tag, html, label) in [
        (HEADER_ID, "header", HEADER_HTML, "アプリの見出し"),
        (RIBBON_ID, "nav", RIBBON_HTML, "アプリの操作"),
    ] {
        if doc.get_element_by_id(id).is_some() {
            continue;
        }
        let el = doc.create_element(tag).map_err(|_| "枠を作れません")?;
        el.set_id(id);
        el.set_inner_html(html);
        let _ = el.set_attribute("aria-label", label);
        let _ = el.set_attribute("lang", "ja");
        listen_clicks(&el)?;
        body.prepend_with_node_1(&el)
            .map_err(|_| "枠を置けません")?;
    }
    apply_side(ribbon_side());
    apply_font_scale(font_scale());
    Ok(())
}

/// 枠の中のボタンが押されたら、その操作をためて解説ペインを描き直す。
fn listen_clicks(el: &Element) -> Result<(), String> {
    let on_click = Closure::<dyn FnMut(Event)>::new(|ev: Event| {
        let action = ev
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|t| t.closest(&format!("[{ACTION_ATTR}]")).ok().flatten())
            .and_then(|b| b.get_attribute(ACTION_ATTR))
            .and_then(|a| ChromeAction::parse(&a));
        if let Some(action) = action {
            ACTIONS.with(|a| a.borrow_mut().push(action));
            CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    ctx.request_repaint();
                }
            });
        }
    });
    el.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .map_err(|_| "click を購読できません")?;
    // 枠はページがあるあいだずっと使う
    on_click.forget();
    Ok(())
}

/// 押されたボタン（押された順）。受け取ったら空にする。
pub fn take_actions() -> Vec<ChromeAction> {
    ACTIONS.with(|a| std::mem::take(&mut *a.borrow_mut()))
}

fn set_hidden(el: &HtmlElement, hidden: bool) {
    el.set_hidden(hidden);
}

fn set_pressed(id: &str, on: bool) {
    if let Some(el) = by_id(id) {
        let _ = el.set_attribute("aria-pressed", if on { "true" } else { "false" });
    }
}

/// 枠の表示を合わせる（前と変わったところだけ）。
pub fn sync(view: &ChromeView) {
    let changed = LAST.with(|l| l.borrow().as_ref() != Some(view));
    if !changed {
        return;
    }
    LAST.with(|l| *l.borrow_mut() = Some(view.clone()));
    if let Some(body) = document().and_then(|d| d.body()) {
        let _ = body
            .class_list()
            .toggle_with_force(VISIBLE_CLASS, view.visible);
    }
    if !view.visible {
        return;
    }
    if let Some(t) = by_id("chrome-title") {
        t.set_text_content(Some(&view.title));
        t.set_title(&view.title);
    }
    if let Some(f) = by_id("chrome-font") {
        set_hidden(&f, !view.model.font_size);
    }
    if let Some(b) = by_id("chrome-bookmark") {
        set_hidden(&b, !view.model.bookmark);
        let tip = if view.bookmark_set {
            "付箋（貼ってあります）"
        } else {
            "付箋を貼る"
        };
        b.set_title(tip);
        let _ = b.set_attribute("aria-label", tip);
        let _ = b
            .class_list()
            .toggle_with_force("chrome-on", view.bookmark_set);
    }
    if let Some(t) = by_id("chrome-translate") {
        set_hidden(&t, !view.model.translate);
        set_pressed("chrome-translate", view.translating);
    }
    if let Some(s) = by_id("chrome-share") {
        set_hidden(&s, !view.model.share);
    }
    if let Some(b) = by_id("chrome-back") {
        set_hidden(&b, view.back_title.is_none());
        if let Some(t) = &view.back_title {
            let tip = format!("元の論文に戻る: {t}");
            b.set_title(&tip);
            let _ = b.set_attribute("aria-label", &tip);
        }
    }
    if let Some(t) = by_id("chrome-trail") {
        // 2 本以上読み進めたら出す
        set_hidden(&t, view.trail_count < 2);
        t.set_text_content(Some(&format!("\u{E39C} {}", view.trail_count)));
    }
    if let Some(llm) = by_id("chrome-llm") {
        let (level, text, detail) = &view.llm;
        let _ = llm.set_attribute(
            "data-level",
            match level {
                LlmLevel::Checking => "checking",
                LlmLevel::Ok => "ok",
                LlmLevel::Error => "error",
            },
        );
        if let Ok(Some(span)) = llm.query_selector("span") {
            span.set_text_content(Some(text));
        }
        llm.set_title(&format!("{detail}\n押すと、つながりの確認と設定を開きます"));
    }
    set_pressed("ribbon-search", view.search_active);
    set_pressed("ribbon-library", view.library_active);
    if let Some(p) = by_id("ribbon-palette") {
        set_hidden(&p, !view.palette);
    }
    if let Some(f) = by_id("ribbon-feedback") {
        set_hidden(&f, !view.feedback);
    }
    if let Some(t) = by_id("ribbon-theme") {
        t.set_text_content(Some(view.theme_icon));
        t.set_title(view.theme_tip);
        let _ = t.set_attribute("aria-label", view.theme_tip);
    }
}

// ───────────── アイコンバーの位置 ─────────────

pub fn ribbon_side() -> RibbonSide {
    RibbonSide::parse(load(SIDE_KEY).as_deref())
}

pub fn set_ribbon_side(side: RibbonSide) {
    save(SIDE_KEY, side.as_str());
    apply_side(side);
}

fn apply_side(side: RibbonSide) {
    if let Some(body) = document().and_then(|d| d.body()) {
        let _ = body
            .class_list()
            .toggle_with_force(RIGHT_CLASS, side == RibbonSide::Right);
    }
}

// ───────────── 論文の文字の大きさ（#71） ─────────────

pub fn font_scale() -> f32 {
    parse_font_scale(load(FONT_KEY).as_deref())
}

/// 文字の大きさを 1 段変える（0 なら既定に戻す）。新しい大きさを返す。
pub fn step_font(dir: i32) -> f32 {
    let next = step_font_scale(font_scale(), dir);
    save(FONT_KEY, &next.to_string());
    apply_font_scale(next);
    next
}

/// 解説・論文ライブラリ・設定（egui の画面）の文字の倍率。
pub fn pane_font_scale() -> f32 {
    let max = paper_reader_shared::design::max_pane_scale(crate::dom::is_mobile());
    parse_font_scale(load(PANE_FONT_KEY).as_deref()).min(max)
}

/// egui の画面の文字を 1 段変える（0 なら既定に戻す）。
pub fn step_pane_font(ctx: &egui::Context, dir: i32) {
    let next = step_font_scale(pane_font_scale(), dir);
    save(PANE_FONT_KEY, &next.to_string());
    crate::theme::set_text_scale(ctx, next);
    apply_pane_font_scale(next);
}

/// egui の画面に重ねる入力欄（DOM）の文字も同じ倍率にする。
pub fn apply_pane_font_scale(scale: f32) {
    if let Some(pane) = by_id("explain-pane") {
        let _ = pane
            .style()
            .set_property("--pane-font-scale", &scale.to_string());
    }
}

fn apply_font_scale(scale: f32) {
    if let Some(paper) = by_id("paper") {
        let _ = paper
            .style()
            .set_property("--paper-font-scale", &scale.to_string());
    }
    if let Some(level) = by_id("chrome-font-level") {
        level.set_text_content(Some(&format!("{}%", (scale * 100.0).round())));
    }
}
