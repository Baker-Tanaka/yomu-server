//! PDF の描画 Worker（crates/pdf-worker、hayro）とのやりとり。
//!
//! - Worker は PDF を初めて開くときに起動する（それまで wasm を読み込まない）。以後はページがあるあいだ使い続ける
//! - 送るのは `{ json, data? }`。PDF の中身と描いた画素（data）は ArrayBuffer のまま移す（コピーしない）
//! - 開く（Open）は Promise で待てるようにし、描画（Rendered）・文字（Text）は pdf_app.rs に渡す
//! - Worker は wasm を読み込み終えてから受け口を付けるので、`ready` が届くまでは送るものをためておく
//!   （先に送ると受け口が無く、メッセージが失われる）

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use js_sys::{Array, ArrayBuffer, Function, Object, Promise, Reflect, Uint8Array};
use paper_reader_shared::pdf_render::{PageSize, WorkerRequest, WorkerResponse};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{MessageEvent, Worker};

/// trunk が dist に置く Worker の起動用のスクリプト（index.html の data-type="worker"）
const WORKER_URL: &str = "/paper-reader-pdf-worker_loader.js";
/// 開く（Worker の起動・PDF の読み込み）を待つ上限（ミリ秒）
const OPEN_TIMEOUT_MS: i32 = 30_000;

struct Engine {
    worker: Worker,
    /// Worker が受け取れるようになったか（`ready` が届いたか）
    ready: bool,
    /// ready の前に送ろうとしたもの（メッセージ, 移すもの）
    queue: Vec<(Object, Array)>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    /// 開いている途中の PDF（番号 → Promise の resolve と reject）
    static OPENING: RefCell<HashMap<u32, (Function, Function)>> = RefCell::new(HashMap::new());
    static NEXT_DOC: Cell<u32> = const { Cell::new(1) };
}

fn js_error(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|err| String::from(err.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

/// Worker を起動する（起動済みなら何もしない）。
fn ensure_started() -> Result<(), String> {
    if ENGINE.with(|e| e.borrow().is_some()) {
        return Ok(());
    }
    let worker = Worker::new(WORKER_URL)
        .map_err(|e| format!("PDF の描画を始められません（{}）", js_error(&e)))?;
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(|ev: MessageEvent| {
        on_message(&ev.data());
    });
    worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    let on_error = Closure::<dyn FnMut(JsValue)>::new(|e: JsValue| {
        log::error!("PDF の描画の Worker でエラー: {}", js_error(&e));
        restart_later();
    });
    worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
    ENGINE.with(|e| {
        *e.borrow_mut() = Some(Engine {
            worker,
            ready: false,
            queue: Vec::new(),
            _on_message: on_message,
            _on_error: on_error,
        });
    });
    Ok(())
}

/// Worker が読み込めない・落ちた（hayro の panic など）とき: 止めて捨て、待っているものを失敗にする。
/// 次に開くときに起動し直す。Engine は今呼ばれている関数を持っているので、呼び出しが終わってから捨てる。
fn restart_later() {
    let pending: Vec<_> = OPENING.with(|o| o.borrow_mut().drain().collect());
    for (_, (_, reject)) in pending {
        let _ = reject.call1(
            &JsValue::NULL,
            &JsValue::from_str("PDF の描画の部品が止まりました。もう一度開いてください"),
        );
    }
    crate::pdf_app::on_worker_dead();
    wasm_bindgen_futures::spawn_local(async {
        if let Some(engine) = ENGINE.with(|e| e.borrow_mut().take()) {
            engine.worker.terminate();
        }
    });
}

/// Worker に送る（`data` は移す）。
pub fn send(request: &WorkerRequest, data: Option<&ArrayBuffer>) {
    let Ok(json) = serde_json::to_string(request) else {
        return;
    };
    let message = Object::new();
    let _ = Reflect::set(&message, &"json".into(), &JsValue::from_str(&json));
    let transfer = Array::new();
    if let Some(buffer) = data {
        let _ = Reflect::set(&message, &"data".into(), buffer);
        transfer.push(buffer);
    }
    ENGINE.with(|e| {
        let mut e = e.borrow_mut();
        let Some(engine) = e.as_mut() else {
            return;
        };
        if !engine.ready {
            engine.queue.push((message, transfer));
            return;
        }
        post(&engine.worker, &message, &transfer);
    });
}

fn post(worker: &Worker, message: &Object, transfer: &Array) {
    if let Err(err) = worker.post_message_with_transfer(message, transfer) {
        log::error!("PDF の描画に送れません: {}", js_error(&err));
    }
}

fn on_message(message: &JsValue) {
    let response = Reflect::get(message, &"json".into())
        .ok()
        .and_then(|v| v.as_string())
        .and_then(|s| serde_json::from_str::<WorkerResponse>(&s).ok());
    let Some(response) = response else {
        return;
    };
    let data = Reflect::get(message, &"data".into())
        .ok()
        .and_then(|v| v.dyn_into::<ArrayBuffer>().ok());
    match response {
        WorkerResponse::Ready => ENGINE.with(|e| {
            if let Some(engine) = e.borrow_mut().as_mut() {
                engine.ready = true;
                for (message, transfer) in engine.queue.drain(..) {
                    post(&engine.worker, &message, &transfer);
                }
            }
        }),
        WorkerResponse::Opened { doc, pages } => {
            if let Some((resolve, _)) = OPENING.with(|o| o.borrow_mut().remove(&doc)) {
                let json = serde_json::to_string(&pages).unwrap_or_default();
                let _ = resolve.call1(&JsValue::NULL, &JsValue::from_str(&json));
            }
        }
        WorkerResponse::Error {
            doc,
            req: None,
            message,
        } => {
            if let Some((_, reject)) = OPENING.with(|o| o.borrow_mut().remove(&doc)) {
                let _ = reject.call1(&JsValue::NULL, &JsValue::from_str(&message));
            }
        }
        WorkerResponse::Rendered {
            doc,
            page,
            req,
            width,
            height,
        } => match data {
            Some(buffer) => {
                let pixels = Uint8Array::new(&buffer).to_vec();
                crate::pdf_app::on_rendered(doc, page, req, width, height, pixels);
            }
            None => crate::pdf_app::on_error(doc, req, "描いた画像を受け取れません"),
        },
        WorkerResponse::Text {
            doc,
            page,
            req,
            glyphs,
            images,
        } => crate::pdf_app::on_text(doc, page, req, glyphs, images),
        WorkerResponse::Outline {
            doc,
            req,
            entries,
            words,
        } => crate::pdf_app::on_outline(doc, req, entries, words),
        WorkerResponse::Measured { doc, req, pages } => {
            crate::pdf_app::on_measured(doc, req, pages);
        }
        WorkerResponse::Error {
            doc,
            req: Some(req),
            message,
        } => crate::pdf_app::on_error(doc, req, &message),
    }
}

/// PDF の中身を Worker に渡して開く。(文書の番号, 各ページの大きさ)
pub async fn open(bytes: Uint8Array) -> Result<(u32, Vec<PageSize>), String> {
    ensure_started()?;
    let doc = NEXT_DOC.with(|n| {
        let doc = n.get();
        n.set(doc.wrapping_add(1).max(1));
        doc
    });
    let promise = Promise::new(&mut |resolve, reject| {
        OPENING.with(|o| o.borrow_mut().insert(doc, (resolve, reject)));
    });
    // 中身はコピーせずに移す（このあと呼び出し側では使えなくなる）
    let buffer = if bytes.byte_offset() == 0 && bytes.byte_length() == bytes.buffer().byte_length()
    {
        bytes.buffer()
    } else {
        bytes.slice(0, bytes.length()).buffer()
    };
    send(&WorkerRequest::Open { doc }, Some(&buffer));
    // Worker が起動しない・応えないときに待ち続けない
    if let Some(window) = web_sys::window() {
        let timeout = Closure::once_into_js(move || {
            if let Some((_, reject)) = OPENING.with(|o| o.borrow_mut().remove(&doc)) {
                let _ = reject.call1(
                    &JsValue::NULL,
                    &JsValue::from_str("PDF の描画が応えません。もう一度開いてください"),
                );
            }
        });
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            OPEN_TIMEOUT_MS,
        );
    }
    let json = JsFuture::from(promise)
        .await
        .map_err(|e| js_error(&e))?
        .as_string()
        .unwrap_or_default();
    let pages: Vec<PageSize> =
        serde_json::from_str(&json).map_err(|_| "PDF のページを読めません".to_string())?;
    Ok((doc, pages))
}

/// 開いた PDF を Worker から捨てる。
pub fn close(doc: u32) {
    OPENING.with(|o| o.borrow_mut().remove(&doc));
    send(&WorkerRequest::Close { doc }, None);
}
