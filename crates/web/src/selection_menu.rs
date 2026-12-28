//! 本文で選択した語・文のすぐそばに出す操作メニュー（`#selection-menu`）。
//! 解説ペインまで指やマウスを運ばずに、解説・付箋・コピー・発音・Web 検索ができる。
//! PDF（`#pdf_canvas` の egui）で選んだときも同じメニューを出す（位置は pdf_ui.rs が `place_pdf` で渡す）。

use std::cell::{Cell, RefCell};

use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::Closure;
use web_sys::{Document, Element, Event, HtmlElement, PointerEvent, ResizeObserver};

use crate::dom;

const MENU_ID: &str = "selection-menu";
/// ボタンの操作の種類を持つ属性
const ACTION_ATTR: &str = "data-action";
/// 選択とのすき間（px）。下に出すときは、スマホの選択のつまみを避けて広めに空ける
const GAP_ABOVE_PX: f64 = 8.0;
const GAP_BELOW_PX: f64 = 14.0;
const GAP_BELOW_TOUCH_PX: f64 = 28.0;
const EDGE_PX: f64 = 8.0;
/// 選択が消えてから閉じるまでの時間。スマホではボタンを押すと先に選択が消えるので、押せるように待つ
const HIDE_DELAY_MS: i32 = 350;
/// スマホで選択の範囲を調整している間はメニューを隠し、この時間変わらなければ出す
const SETTLE_DELAY_MS: i32 = 600;
/// 「コピーしました」を見せてから閉じるまでの時間
const COPIED_MS: i32 = 900;

/// メニューのボタンで、アプリ（解説ペイン）に頼む操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Explain,
    Bookmark,
    /// 選んだ文字を、その位置を開くリンクと一緒に引用としてコピーする（#93）
    Quote,
}

thread_local! {
    /// 表示中のメニューが対象にしている語・文
    static TEXT: RefCell<String> = const { RefCell::new(String::new()) };
    /// 閉じる予定のタイマー
    static HIDE_TIMER: Cell<Option<i32>> = const { Cell::new(None) };
    /// 範囲の調整が落ち着いたら出し直すタイマー（Some の間は隠しておく）
    static SETTLE_TIMER: Cell<Option<i32>> = const { Cell::new(None) };
    /// PDF で選んでいるとき、その範囲の画面の枠（CSS px。左・上・右・下）。
    /// 外側の Some は PDF のメニュー、内側の None は選んだ範囲が画面の外
    static PDF_RECT: Cell<Option<Option<Rect>>> = const { Cell::new(None) };
}

/// 画面の枠（CSS px。左・上・右・下）
pub type Rect = (f64, f64, f64, f64);

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

fn menu() -> Option<HtmlElement> {
    document()?
        .get_element_by_id(MENU_ID)
        .and_then(|e| e.dyn_into().ok())
}

pub fn hide() {
    cancel_hide();
    cancel_settle();
    PDF_RECT.set(None);
    if let Some(menu) = menu() {
        let _ = menu.set_attribute("hidden", "");
    }
}

fn cancel_hide() {
    if let (Some(handle), Some(window)) = (HIDE_TIMER.take(), web_sys::window()) {
        window.clear_timeout_with_handle(handle);
    }
}

fn hide_after(ms: i32) {
    cancel_hide();
    let Some(window) = web_sys::window() else {
        return;
    };
    let callback = Closure::once_into_js(|| {
        HIDE_TIMER.set(None);
        hide();
    });
    if let Ok(handle) =
        window.set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), ms)
    {
        HIDE_TIMER.set(Some(handle));
    }
}

fn cancel_settle() {
    if let (Some(handle), Some(window)) = (SETTLE_TIMER.take(), web_sys::window()) {
        window.clear_timeout_with_handle(handle);
    }
}

/// 選択が変わっている間は隠し、落ち着いてから出し直す。
/// つまみを動かして範囲を調整するとき、つまみの近くにメニューがあると邪魔になるため。
fn settle() {
    cancel_settle();
    let Some(window) = web_sys::window() else {
        return;
    };
    let callback = Closure::once_into_js(|| {
        SETTLE_TIMER.set(None);
        place();
    });
    if let Ok(handle) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
        callback.unchecked_ref(),
        SETTLE_DELAY_MS,
    ) {
        SETTLE_TIMER.set(Some(handle));
        if let Some(menu) = menu() {
            let _ = menu.style().set_property("visibility", "hidden");
        }
    }
}

/// 選択が確定した語・文のそばに出す。
pub fn show(text: &str) {
    PDF_RECT.set(None);
    // 数式（LaTeX）は読み上げず、Web でも検索しない
    let formula = dom::selected_mode() == Some(paper_reader_shared::Mode::Formula);
    open(text, formula);
}

/// PDF で選んだ語・文のそばに出す。`rect` は選んだ範囲の画面の枠（CSS px）。
pub fn show_pdf(text: &str, rect: Option<Rect>) {
    PDF_RECT.set(Some(rect));
    open(text, false);
}

/// PDF のメニューを、選んだ範囲の今の位置に合わせる（スクロール・拡大縮小）。PDF のメニューが出ていなければ何もしない。
pub fn place_pdf(rect: Option<Rect>) {
    if PDF_RECT.get().is_some() {
        PDF_RECT.set(Some(rect));
        place();
    }
}

fn open(text: &str, formula: bool) {
    cancel_hide();
    TEXT.with(|t| *t.borrow_mut() = text.to_string());
    let Some(menu) = menu() else {
        return;
    };
    set_copy_label(&menu, "コピー");
    for action in ["speak", "search"] {
        if let Ok(Some(button)) = menu.query_selector(&format!("[{ACTION_ATTR}=\"{action}\"]")) {
            // 社外秘の文書の文は、外の検索に送らない
            let closed = action == "search" && crate::outbound::blocked();
            let _ = button.toggle_attribute_with_force("hidden", formula || closed);
        }
    }
    let lens = PDF_RECT.get().is_some() && crate::touch_select::is_touch_device();
    if let Ok(Some(button)) = menu.query_selector(&format!("[{ACTION_ATTR}=\"lens\"]")) {
        let _ = button.toggle_attribute_with_force("hidden", !lens);
    }
    let _ = menu.remove_attribute("hidden");
    place();
}

/// 本文の選択の位置に合わせる（スクロールしたとき）。選択が画面の外なら隠したままにする。
fn place() {
    let Some(menu) = menu().filter(|m| !m.has_attribute("hidden")) else {
        return;
    };
    let style = menu.style();
    let Some(((sel_left, sel_top, sel_right, sel_bottom), area)) = anchor() else {
        let _ = style.set_property("visibility", "hidden");
        return;
    };
    let visible =
        SETTLE_TIMER.get().is_none() && sel_bottom > area.top() && sel_top < area.bottom();
    let _ = style.set_property("visibility", if visible { "visible" } else { "hidden" });

    let (width, height) = (
        f64::from(menu.offset_width()),
        f64::from(menu.offset_height()),
    );
    let center = (sel_left + sel_right) / 2.0;
    let left = (center - width / 2.0)
        .min(area.right() - EDGE_PX - width)
        .max(area.left() + EDGE_PX);
    // スマホは選択の上に OS のメニューが出るので、下に出す（入らなければ上）。
    // PC は続きの行を隠さないよう上に出し、上に入らなければ下に出す
    let mobile = dom::is_mobile();
    let gap = if mobile {
        GAP_BELOW_TOUCH_PX
    } else {
        GAP_BELOW_PX
    };
    let below = sel_bottom + gap;
    let above = sel_top - GAP_ABOVE_PX - height;
    let top = if mobile {
        if below + height <= area.bottom() - EDGE_PX {
            below
        } else {
            above.max(area.top() + EDGE_PX)
        }
    } else if above >= area.top() + EDGE_PX {
        above
    } else if below + height <= area.bottom() - EDGE_PX {
        below
    } else {
        area.top() + EDGE_PX
    };
    let _ = style.set_property("left", &format!("{left:.0}px"));
    let _ = style.set_property("top", &format!("{top:.0}px"));
}

/// メニューを寄せる選択の枠と、その選択がある領域（本文の #paper か PDF の #pdf_canvas）。
fn anchor() -> Option<(Rect, web_sys::DomRect)> {
    match PDF_RECT.get() {
        Some(rect) => {
            let area = document()?
                .get_element_by_id(crate::pdf_app::CANVAS_ID)?
                .get_bounding_client_rect();
            Some((rect?, area))
        }
        None => dom::selection_rect(),
    }
}

fn set_copy_label(menu: &Element, label: &str) {
    if let Ok(Some(button)) = menu.query_selector(&format!("[{ACTION_ATTR}=\"copy\"]")) {
        button.set_text_content(Some(label));
    }
}

/// 選択中の語・文をクリップボードに入れる（ボタンを押した処理の中で呼ぶ）。
fn copy(text: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    if !window.is_secure_context() {
        if let Some(menu) = menu() {
            set_copy_label(&menu, "コピーできません");
        }
        return;
    }
    let promise = window.navigator().clipboard().write_text(text);
    wasm_bindgen_futures::spawn_local(async move {
        let ok = wasm_bindgen_futures::JsFuture::from(promise).await.is_ok();
        if let Some(menu) = menu() {
            set_copy_label(
                &menu,
                if ok {
                    "\u{E182} コピーしました"
                } else {
                    "コピーできません"
                },
            );
        }
        hide_after(COPIED_MS);
    });
}

/// 選んだ語・文を Web（Google）で検索する。新しいタブで開く（ボタンを押した処理の中でないとブラウザが止める）。
/// 検索は端末のブラウザから行い、サーバーは関わらない。
fn search_web(text: &str) {
    let (Some(window), Some(url)) = (web_sys::window(), paper_reader_shared::web_search_url(text))
    else {
        return;
    };
    let _ = window.open_with_url_and_target_and_features(&url, "_blank", "noopener,noreferrer");
}

fn build(doc: &Document) -> Option<Element> {
    let menu = doc.create_element("div").ok()?;
    menu.set_id(MENU_ID);
    let _ = menu.set_attribute("role", "toolbar");
    let _ = menu.set_attribute("aria-label", "選択したテキストの操作");
    let _ = menu.set_attribute("hidden", "");
    let mut buttons = vec![
        ("explain", "解説する"),
        // PDF を指で読むときだけ（紙面の文字が小さいので、段落だけを大きく見せる）
        ("lens", "段落を大きく"),
        ("bookmark", "\u{E3E2} 付箋"),
        ("copy", "コピー"),
        ("quote", "\u{E2E2} 引用"),
    ];
    if dom::can_speak() {
        buttons.push(("speak", "\u{E44A} 発音"));
    }
    buttons.push(("search", "\u{E30C} 検索"));
    for (action, label) in buttons {
        let button = doc.create_element("button").ok()?;
        let _ = button.set_attribute("type", "button");
        let _ = button.set_attribute(ACTION_ATTR, action);
        button.set_text_content(Some(label));
        menu.append_child(&button).ok()?;
    }
    doc.body()?.append_child(&menu).ok()?;
    Some(menu)
}

/// 浮かぶメニューの「解説する」を出すか（選んだらすぐ解説する設定なら、同じ操作が 2 か所にならないよう隠す）。
pub fn show_explain(visible: bool) {
    let Some(button) = document().and_then(|d| {
        d.query_selector(&format!("#{MENU_ID} [{ACTION_ATTR}=\"explain\"]"))
            .ok()
            .flatten()
    }) else {
        return;
    };
    if visible {
        let _ = button.remove_attribute("hidden");
    } else {
        let _ = button.set_attribute("hidden", "");
    }
}

/// メニューが対象にしている語・文。
pub fn current_text() -> String {
    TEXT.with(|t| t.borrow().clone())
}

/// メニューを作り、閉じる・追いかける操作を監視する。
/// リスナーはページの寿命と同じなので、クロージャは意図的に解放しない。
pub fn init(on_action: impl Fn(MenuAction) + 'static) -> Result<(), String> {
    let doc = document().ok_or("document が取得できません")?;
    let paper = doc
        .get_element_by_id("paper")
        .ok_or("#paper が見つかりません")?;
    let menu = build(&doc).ok_or("選択のメニューを作れません")?;

    // ボタンを押しても本文の選択が消えないようにする
    let on_pointerdown = Closure::<dyn FnMut(PointerEvent)>::new(|ev: PointerEvent| {
        ev.prevent_default();
        cancel_hide();
    });
    menu.add_event_listener_with_callback("pointerdown", on_pointerdown.as_ref().unchecked_ref())
        .map_err(|_| "pointerdown を購読できません")?;
    on_pointerdown.forget();

    let on_click = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
        let Some(action) = ev
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|el| el.closest(&format!("[{ACTION_ATTR}]")).ok().flatten())
            .and_then(|el| el.get_attribute(ACTION_ATTR))
        else {
            return;
        };
        cancel_hide();
        let text = TEXT.with(|t| t.borrow().clone());
        // コピーと発音は、ボタンを押した処理の中でないとブラウザが許さない
        match action.as_str() {
            "copy" => copy(&text),
            "speak" => {
                dom::speak(&paper_reader_shared::speakable(&text));
            }
            "search" => {
                hide();
                search_web(&text);
            }
            "explain" => {
                hide();
                on_action(MenuAction::Explain);
            }
            "lens" => {
                hide();
                crate::pdf_app::show_paragraph();
            }
            "bookmark" => {
                hide();
                on_action(MenuAction::Bookmark);
            }
            // クリップボードはボタンを押した処理の中でないと使えないので、その場でアプリに頼む
            "quote" => {
                hide();
                on_action(MenuAction::Quote);
            }
            _ => {}
        }
    });
    menu.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .map_err(|_| "click を購読できません")?;
    on_click.forget();

    let on_selectionchange = Closure::<dyn FnMut()>::new(|| {
        // PDF の選択はブラウザーの選択ではない（閉じるのは pdf_ui.rs が決める）
        if PDF_RECT.get().is_some() {
            return;
        }
        if dom::has_paper_selection() {
            // 範囲を調整している間は追いかける
            cancel_hide();
            // アプリで選ぶとき（touch_select.rs）は、指を離したときに出すので待たない
            if dom::is_mobile() && crate::touch_select::range().is_none() {
                settle();
            }
            place();
        } else {
            hide_after(HIDE_DELAY_MS);
        }
    });
    doc.add_event_listener_with_callback(
        "selectionchange",
        on_selectionchange.as_ref().unchecked_ref(),
    )
    .map_err(|_| "selectionchange を購読できません")?;
    on_selectionchange.forget();

    let on_scroll = Closure::<dyn FnMut()>::new(place);
    paper
        .add_event_listener_with_callback("scroll", on_scroll.as_ref().unchecked_ref())
        .map_err(|_| "scroll を購読できません")?;
    // 本文の大きさが変わると（直近の単語の行が現れる、解説シートが動くなど）選択の位置もずれる
    let observer = ResizeObserver::new(on_scroll.as_ref().unchecked_ref())
        .map_err(|_| "本文の大きさを監視できません")?;
    observer.observe(&paper);
    on_scroll.forget();
    Ok(())
}
