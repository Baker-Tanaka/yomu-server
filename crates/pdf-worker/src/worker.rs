//! Web Worker の受け口。画面からの `{ json, data? }` を受け、[`Engine`] で処理して `{ json, data? }` を返す。
//! PDF の中身と描いた画素（data）は ArrayBuffer のまま移す（コピーしない）。

use std::cell::RefCell;

use js_sys::{Array, ArrayBuffer, Object, Reflect, Uint8Array};
use paper_reader_shared::pdf_render::{WorkerRequest, WorkerResponse};
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::{DedicatedWorkerGlobalScope, MessageEvent};

use crate::engine::Engine;

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
}

fn scope() -> DedicatedWorkerGlobalScope {
    js_sys::global().unchecked_into()
}

/// 受け口を付け、動き始めたことを知らせる。
pub fn start() {
    let on_message = Closure::<dyn FnMut(MessageEvent)>::new(|ev: MessageEvent| {
        handle(&ev.data());
    });
    scope().set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    // Worker があるあいだずっと使う
    on_message.forget();
    post(&WorkerResponse::Ready, None);
}

fn post(response: &WorkerResponse, data: Option<Vec<u8>>) {
    let Ok(json) = serde_json::to_string(response) else {
        return;
    };
    let message = Object::new();
    let _ = Reflect::set(&message, &"json".into(), &JsValue::from_str(&json));
    let transfer = Array::new();
    if let Some(bytes) = data {
        let buffer = Uint8Array::from(bytes.as_slice()).buffer();
        let _ = Reflect::set(&message, &"data".into(), &buffer);
        transfer.push(&buffer);
    }
    if let Err(e) = scope().post_message_with_transfer(&message, &transfer) {
        web_sys::console::error_1(&e);
    }
}

fn handle(message: &JsValue) {
    let request = Reflect::get(message, &"json".into())
        .ok()
        .and_then(|v| v.as_string())
        .and_then(|s| serde_json::from_str::<WorkerRequest>(&s).ok());
    let Some(request) = request else {
        return;
    };
    let data = || {
        Reflect::get(message, &"data".into())
            .ok()
            .and_then(|v| v.dyn_into::<ArrayBuffer>().ok())
            .map(|b| Uint8Array::new(&b).to_vec())
    };
    ENGINE.with(|engine| {
        let mut engine = engine.borrow_mut();
        match request {
            WorkerRequest::Open { doc } => {
                let result = data()
                    .ok_or_else(|| "PDF の中身がありません".to_string())
                    .and_then(|bytes| engine.open(doc, bytes));
                match result {
                    Ok(pages) => post(&WorkerResponse::Opened { doc, pages }, None),
                    Err(message) => post(
                        &WorkerResponse::Error {
                            doc,
                            req: None,
                            message,
                        },
                        None,
                    ),
                }
            }
            WorkerRequest::Render {
                doc,
                page,
                scale,
                req,
                dark,
            } => match if dark {
                engine.render_dark(doc, page, scale)
            } else {
                engine.render(doc, page, scale)
            } {
                Ok((width, height, pixels)) => post(
                    &WorkerResponse::Rendered {
                        doc,
                        page,
                        req,
                        width,
                        height,
                    },
                    Some(pixels),
                ),
                Err(message) => post(
                    &WorkerResponse::Error {
                        doc,
                        req: Some(req),
                        message,
                    },
                    None,
                ),
            },
            WorkerRequest::Outline { doc, req } => match engine.outline(doc) {
                Ok((entries, words)) => post(
                    &WorkerResponse::Outline {
                        doc,
                        req,
                        entries,
                        words,
                    },
                    None,
                ),
                Err(message) => post(
                    &WorkerResponse::Error {
                        doc,
                        req: Some(req),
                        message,
                    },
                    None,
                ),
            },
            WorkerRequest::Text { doc, page, req } => match engine.text(doc, page) {
                Ok((glyphs, images)) => post(
                    &WorkerResponse::Text {
                        doc,
                        page,
                        req,
                        glyphs,
                        images,
                    },
                    None,
                ),
                Err(message) => post(
                    &WorkerResponse::Error {
                        doc,
                        req: Some(req),
                        message,
                    },
                    None,
                ),
            },
            WorkerRequest::Measure { doc, pages, req } => post(
                &WorkerResponse::Measured {
                    doc,
                    req,
                    pages: engine.measure(doc, &pages),
                },
                None,
            ),
            WorkerRequest::Close { doc } => engine.close(doc),
        }
    });
}
