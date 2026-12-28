//! WebMCP（#111）: ブラウザーの AI エージェントに、このタブで使えるツール（assets/webmcp.js）を見せる。
//!
//! - ブラウザーが `document.modelContext`（古い版は `navigator.modelContext`）を持ち、ログインしているときだけ
//!   webmcp.js を import() して登録する。持たないブラウザーでは何も読み込まない（体感速度を落とさない）
//! - ツールはこのタブのログインで同じオリジンの API を呼ぶ。トークンは使わない。書き込むツールは実行の前に利用者に確かめる
//! - ログアウトしたら登録を外す

use std::cell::{Cell, RefCell};

use js_sys::{Function, Promise, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

const GLUE_URL: &str = "/webmcp.js";
/// ツールが書き込んだあとに webmcp.js が window に送る合図
const CHANGED_EVENT: &str = "yomu-webmcp-changed";

/// 登録の状態（設定・取り込みの画面に出す）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// まだ確かめていない
    Unknown,
    /// ブラウザーが WebMCP を持たない
    Unsupported,
    /// 登録中
    Installing,
    /// 登録した（ツールの数）
    Installed(u32),
    Failed(String),
}

thread_local! {
    static STATUS: RefCell<Status> = const { RefCell::new(Status::Unknown) };
    /// 登録したときのログインの状態（変わったら登録し直す・外す）
    static INSTALLED_FOR: Cell<Option<bool>> = const { Cell::new(None) };
    static GLUE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

/// AI エージェント・ファイルからの取り込みで変わりうる一覧を、画面を移らなくても出るように読み直す。
pub fn refresh_views(ctx: &eframe::egui::Context) {
    crate::mylib_view::mark_stale();
    crate::pdf_view::mark_list_stale();
    crate::lineage_view::refresh_list(ctx);
    ctx.request_repaint();
}

/// 書き込みの合図を受け取る（ページがあるあいだ 1 度だけ付ける）。
fn listen_changes(ctx: &eframe::egui::Context) {
    thread_local! {
        static LISTENING: Cell<bool> = const { Cell::new(false) };
    }
    if LISTENING.replace(true) {
        return;
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let ctx = ctx.clone();
    let on_change = Closure::<dyn FnMut()>::new(move || refresh_views(&ctx));
    if window
        .add_event_listener_with_callback(CHANGED_EVENT, on_change.as_ref().unchecked_ref())
        .is_err()
    {
        log::warn!("WebMCP の更新の合図を受け取れません");
    }
    on_change.forget();
}

pub fn status() -> Status {
    STATUS.with(|s| s.borrow().clone())
}

fn set(s: Status) {
    STATUS.with(|x| *x.borrow_mut() = s);
}

/// ブラウザーが WebMCP を持つか。
pub fn supported() -> bool {
    Function::new_no_args(
        "return !!((typeof document !== 'undefined' && document.modelContext) || (typeof navigator !== 'undefined' && navigator.modelContext))",
    )
    .call0(&JsValue::NULL)
    .ok()
    .and_then(|v| v.as_bool())
    .unwrap_or(false)
}

/// 毎フレーム呼ぶ（ログインの状態が変わったときだけ動く）。
pub fn sync(ctx: &eframe::egui::Context, logged_in: bool) {
    if INSTALLED_FOR.with(Cell::get) == Some(logged_in) {
        return;
    }
    INSTALLED_FOR.with(|c| c.set(Some(logged_in)));
    listen_changes(ctx);
    if !supported() {
        set(Status::Unsupported);
        return;
    }
    let ctx = ctx.clone();
    if logged_in {
        set(Status::Installing);
        wasm_bindgen_futures::spawn_local(async move {
            let spec = JsValue::from_str(paper_reader_shared::lineage::SPEC);
            let template = JsValue::from_str(paper_reader_shared::lineage::TEMPLATE_XML);
            match call("install", &[spec, template]).await {
                Ok(n) => set(Status::Installed(n.as_f64().unwrap_or(0.0) as u32)),
                Err(e) => set(Status::Failed(e)),
            }
            ctx.request_repaint();
        });
    } else if GLUE.with(|g| g.borrow().is_some()) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = call("uninstall", &[]).await;
            set(Status::Unknown);
            ctx.request_repaint();
        });
    }
}

async fn call(name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let module = glue().await?;
    let f: Function = Reflect::get(&module, &JsValue::from_str(name))
        .map_err(|e| js_error(&e))?
        .dyn_into()
        .map_err(|_| format!("webmcp.js に {name} がありません"))?;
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
        .map_err(|e| format!("WebMCP の部品を読めません: {}", js_error(&e)))?;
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
