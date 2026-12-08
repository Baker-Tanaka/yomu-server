//! 不具合・要望のスクリーンショットと、どの画面からも報告を書ける浮かぶボタン（`#feedback-fab`）。
//!
//! - ボタン（DOM）は index.html にあり、フィードバックの機能が有効でログインしているときだけ出す。
//!   ドラッグで動かせて、位置は localStorage に覚える（assets/feedback_shot.js）
//! - 押すと、まず今の画面を撮ってから報告の画面を開く（報告の画面が写らないように）。
//!   egui の側は eframe のスクリーンショット、本文などの DOM の側は feedback_shot.js が描いて重ねる
//! - feedback_shot.js はボタンを出すときに初めて import() する（機能がオフなら読み込まない）

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

use eframe::egui;
use js_sys::{Function, Promise, Reflect, Uint8Array};
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

/// 浮かぶボタンの要素
const FAB_ID: &str = "feedback-fab";
/// trunk が dist にコピーする JS
const GLUE_URL: &str = "/feedback_shot.js";

thread_local! {
    static GLUE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    /// ボタンが押された（次の描画で報告を始める）
    static TAPPED: Cell<bool> = const { Cell::new(false) };
    /// ボタンに操作を付けたか（付け始めたか）
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    /// 今の表示（出す・隠す）。変わったときだけ DOM を触る
    static SHOWN: Cell<Option<bool>> = const { Cell::new(None) };
}

/// eframe が撮った egui の画素（コールバックは Send が要るので、ここに置いて次の描画で取り出す）
static CAPTURED: Mutex<Option<Arc<egui::ColorImage>>> = Mutex::new(None);

/// 撮ったスクリーンショット（画面で見せる画素と、保存する JPEG）。
#[derive(Clone)]
pub struct Shot {
    pub texture: egui::TextureHandle,
    /// 保存する JPEG（web_sys::Blob）。保存したものを読んだときは None
    pub blob: Option<web_sys::Blob>,
    pub size: [usize; 2],
    /// 本文を簡易な描き方（文字と画像だけ）で撮った
    pub text_only: bool,
}

impl std::fmt::Debug for Shot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shot").field("size", &self.size).finish()
    }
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

/// 今の画面（egui の側）を撮るよう頼む。撮れたら [`take_captured`] で取り出せる。
pub fn request(ctx: &egui::Context) {
    let repaint = ctx.clone();
    ctx.request_screenshot(move |image| {
        if let Ok(mut slot) = CAPTURED.lock() {
            *slot = Some(image);
        }
        repaint.request_repaint();
    });
}

pub fn take_captured() -> Option<Arc<egui::ColorImage>> {
    CAPTURED.lock().ok().and_then(|mut slot| slot.take())
}

/// egui の画素に本文などの DOM を重ね、保存する JPEG と画面で見せる画素にする。
pub async fn compose(ctx: &egui::Context, image: Arc<egui::ColorImage>) -> Result<Shot, String> {
    let [w, h] = image.resolution();
    let mut bytes = Vec::with_capacity(w * h * 4);
    for p in image.pixels() {
        bytes.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    let rgba = Uint8Array::from(bytes.as_slice());
    drop(bytes);
    let out = call(
        "compose",
        &[
            rgba.into(),
            JsValue::from(w as u32),
            JsValue::from(h as u32),
        ],
    )
    .await?;
    let blob: web_sys::Blob = get(&out, "blob")?
        .dyn_into()
        .map_err(|_| "画像を作れませんでした".to_string())?;
    let mode = get(&out, "mode")?.as_string().unwrap_or_default();
    let (texture, size) = texture_of(ctx, &out, "feedback-shot")?;
    Ok(Shot {
        texture,
        blob: Some(blob),
        size,
        text_only: mode == "text",
    })
}

/// 保存したスクリーンショットを読む（拡大して見せる用）。
pub async fn load_saved(ctx: &egui::Context, id: i64) -> Result<Shot, String> {
    let out = call(
        "decode",
        &[JsValue::from_str(&format!("/api/feedback/{id}/screenshot"))],
    )
    .await?;
    let (texture, size) = texture_of(ctx, &out, &format!("feedback-shot-{id}"))?;
    Ok(Shot {
        texture,
        blob: None,
        size,
        text_only: false,
    })
}

/// 撮った画像を別のタブで開く（スマホではそこで拡大できる）。
pub fn open_blob(blob: &web_sys::Blob) {
    let blob = blob.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = call("openBlob", &[blob.into()]).await {
            log::warn!("画像を開けません: {e}");
        }
    });
}

/// 保存したスクリーンショットを別のタブで開く。
pub fn open_saved(id: i64) {
    if let Some(w) = web_sys::window() {
        let _ = w.open_with_url_and_target(&format!("/api/feedback/{id}/screenshot"), "_blank");
    }
}

fn texture_of(
    ctx: &egui::Context,
    out: &JsValue,
    name: &str,
) -> Result<(egui::TextureHandle, [usize; 2]), String> {
    let w = get(out, "width")?.as_f64().unwrap_or(0.0) as usize;
    let h = get(out, "height")?.as_f64().unwrap_or(0.0) as usize;
    let rgba: Uint8Array = get(out, "rgba")?
        .dyn_into()
        .map_err(|_| "画素を読めません".to_string())?;
    let pixels = rgba.to_vec();
    if w == 0 || h == 0 || pixels.len() != w * h * 4 {
        return Err("画像の大きさが合いません".into());
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels);
    Ok((
        ctx.load_texture(name, image, egui::TextureOptions::LINEAR),
        [w, h],
    ))
}

fn get(v: &JsValue, key: &str) -> Result<JsValue, String> {
    Reflect::get(v, &JsValue::from_str(key)).map_err(|e| js_error(&e))
}

/// feedback_shot.js の関数を呼ぶ（Promise なら待つ）。初回は import() でモジュールを読む。
async fn call(name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let module = glue().await?;
    let f: Function = get(&module, name)?
        .dyn_into()
        .map_err(|_| format!("feedback_shot.js に {name} がありません"))?;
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
        .map_err(|e| format!("スクリーンショットの部品を読めません: {}", js_error(&e)))?;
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
