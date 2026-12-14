//! ネット記事（#79）をアプリの中で開く枠。マイライブラリに登録した記事の「読む」で、画面いっぱいに重ねて出す。
//!
//! - サーバーは記事を取得も保存もしない。ブラウザーが <iframe> で記事のサイトを直接開くだけ
//! - iframe は sandbox（スクリプト・フォーム・新しいタブは許すが、このアプリのページを動かす top-navigation は許さない）と
//!   referrerpolicy=no-referrer で開く。開ける URL は shared の `normalize_article_url` を通った https だけ
//! - サイトが枠の中での表示を断っている（X-Frame-Options など）と白いままなので、「↗ 新しいタブで開く」を常に出す
//! - ✕ か Esc で閉じる（閉じたら about:blank にして、記事のスクリプトを止める）

use std::cell::RefCell;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{HtmlElement, KeyboardEvent};

const ROOT_ID: &str = "web-viewer";

const ROOT_HTML: &str = r#"<div class="wv-bar">
  <span class="wv-icon" aria-hidden="true">🌐</span>
  <span class="wv-title"></span>
  <a class="wv-ext" target="_blank" rel="noreferrer">↗ 新しいタブで開く</a>
  <button type="button" class="wv-close" aria-label="記事を閉じる">✕ 閉じる</button>
</div>
<p class="wv-hint">白いままのときは、サイトがほかのアプリの中での表示を断っています。「↗ 新しいタブで開く」で読めます。</p>
<iframe class="wv-frame" title="ネット記事" referrerpolicy="no-referrer"
  sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-popups-to-escape-sandbox"></iframe>"#;

thread_local! {
    static ROOT: RefCell<Option<HtmlElement>> = const { RefCell::new(None) };
}

/// 記事を開く。`url` が https の記事の URL でなければ何もしない（false）。
pub fn open(url: &str, title: &str) -> bool {
    let Ok(url) = paper_reader_shared::mylib::normalize_article_url(url) else {
        return false;
    };
    let Some(root) = root() else {
        return false;
    };
    if let Some(t) = root.query_selector(".wv-title").ok().flatten() {
        t.set_text_content(Some(title));
    }
    if let Some(a) = root.query_selector(".wv-ext").ok().flatten() {
        let _ = a.set_attribute("href", &url);
    }
    if let Some(f) = root.query_selector(".wv-frame").ok().flatten() {
        let _ = f.set_attribute("src", &url);
    }
    root.set_hidden(false);
    true
}

/// 閉じる（記事を about:blank にして止める）。
pub fn close() {
    ROOT.with(|r| {
        if let Some(root) = r.borrow().as_ref() {
            root.set_hidden(true);
            if let Some(f) = root.query_selector(".wv-frame").ok().flatten() {
                let _ = f.set_attribute("src", "about:blank");
            }
        }
    });
}

/// 開いているか。
pub fn is_open() -> bool {
    ROOT.with(|r| r.borrow().as_ref().is_some_and(|e| !e.hidden()))
}

/// 枠を作る（初めて開くときに 1 度だけ）。
fn root() -> Option<HtmlElement> {
    if let Some(r) = ROOT.with(|r| r.borrow().clone()) {
        return Some(r);
    }
    let doc = web_sys::window()?.document()?;
    let root: HtmlElement = doc.create_element("div").ok()?.dyn_into().ok()?;
    root.set_id(ROOT_ID);
    let _ = root.set_attribute("role", "dialog");
    let _ = root.set_attribute("aria-label", "ネット記事");
    root.set_hidden(true);
    root.set_inner_html(ROOT_HTML);
    doc.body()?.append_child(&root).ok()?;

    if let Some(btn) = root.query_selector(".wv-close").ok().flatten() {
        let on_close = Closure::<dyn FnMut()>::new(close);
        let _ = btn.add_event_listener_with_callback("click", on_close.as_ref().unchecked_ref());
        on_close.forget();
    }
    let on_key = Closure::<dyn FnMut(KeyboardEvent)>::new(|ev: KeyboardEvent| {
        if ev.key() == "Escape" && is_open() {
            // egui の Esc（論文ライブラリを閉じるなど）まで届かないよう、捕まえる段階で止める
            ev.prevent_default();
            ev.stop_propagation();
            close();
        }
    });
    let _ = web_sys::window()?.add_event_listener_with_callback_and_bool(
        "keydown",
        on_key.as_ref().unchecked_ref(),
        true,
    );
    on_key.forget();

    ROOT.with(|r| *r.borrow_mut() = Some(root.clone()));
    Some(root)
}
