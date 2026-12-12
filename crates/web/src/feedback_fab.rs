//! どの画面からも報告を書ける浮かぶボタン（`#feedback-fab`）。
//!
//! - ボタン（DOM）は index.html にあり、フィードバックの機能が有効でログインしているときだけ出す。
//!   ドラッグで動かせて、位置は localStorage に覚える（assets/feedback_fab.js）
//! - feedback_fab.js はボタンを出すときに初めて import() する（機能がオフなら読み込まない）

use std::cell::{Cell, RefCell};

use eframe::egui;
use js_sys::{Function, Promise, Reflect};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

/// 浮かぶボタンの要素
const FAB_ID: &str = "feedback-fab";
/// trunk が dist にコピーする JS
const GLUE_URL: &str = "/feedback_fab.js";

thread_local! {
    static GLUE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    /// ボタンが押された（次の描画で報告を始める）
    static TAPPED: Cell<bool> = const { Cell::new(false) };
    /// ボタンに操作を付けたか（付け始めたか）
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    /// 今の表示（出す・隠す）。変わったときだけ DOM を触る
    static SHOWN: Cell<Option<bool>> = const { Cell::new(None) };
}

/// 浮かぶボタンを出す・隠す。初めて出すときに JS を読み込んで操作を付ける。
pub fn sync_fab(ctx: &egui::Context, show: bool) {
    if SHOWN.get() == Some(show) {
        return;
    }
    SHOWN.set(Some(show));
    let Some(fab) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(FAB_ID))
    else {
        return;
    };
    if show {
        let _ = fab.remove_attribute("hidden");
    } else {
        let _ = fab.set_attribute("hidden", "");
    }
    if show && !INSTALLED.get() {
        INSTALLED.set(true);
        let ctx = ctx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let on_tap = Closure::<dyn FnMut()>::new(move || {
                TAPPED.set(true);
                ctx.request_repaint();
            });
            let result = call("installFab", &[on_tap.as_ref().clone()]).await;
            // ボタンはページがあるあいだずっと使う
            on_tap.forget();
            if let Err(e) = result {
                log::warn!("報告のボタンを用意できません: {e}");
                INSTALLED.set(false);
            }
        });
    }
}

/// ボタンが押されたか（押されていたら印を消して true）。
pub fn take_tap() -> bool {
    TAPPED.replace(false)
}

fn get(v: &JsValue, key: &str) -> Result<JsValue, String> {
    Reflect::get(v, &JsValue::from_str(key)).map_err(|e| js_error(&e))
}

/// feedback_fab.js の関数を呼ぶ（Promise なら待つ）。初回は import() でモジュールを読む。
async fn call(name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let module = glue().await?;
    let f: Function = get(&module, name)?
        .dyn_into()
        .map_err(|_| format!("feedback_fab.js に {name} がありません"))?;
    let args: js_sys::Array = args.iter().collect();
    let value = f.apply(&JsValue::NULL, &args).map_err(|e| js_error(&e))?;
    match value.dyn_into::<Promise>() {
        Ok(p) => JsFuture::from(p).await.map_err(|e| js_error(&e)),
        Err(v) => Ok(v),
    }
}

async fn glue() -> Result<JsValue, String> {
    if let Some(m) = GLUE.with(|g| g.borrow().clone()) {
        return Ok(m);
    }
    let import = Function::new_with_args("u", "return import(u)");
    let promise: Promise = import
        .call1(&JsValue::NULL, &JsValue::from_str(GLUE_URL))
        .map_err(|e| js_error(&e))?
        .dyn_into()
        .map_err(|_| "import() が Promise を返しません".to_string())?;
    let module = JsFuture::from(promise)
        .await
        .map_err(|e| format!("報告のボタンの部品を読めません: {}", js_error(&e)))?;
    GLUE.with(|g| *g.borrow_mut() = Some(module.clone()));
    Ok(module)
}

fn js_error(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|err| String::from(err.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}
