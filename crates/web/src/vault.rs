//! Obsidian の保管庫（フォルダ）へ、ブラウザーから直接書く（#123）。サーバーは利用者の保管庫に触らない。
//!
//! - 使えるのは File System Access API を持つブラウザー（Chrome・Edge）だけ。無ければ ZIP で渡す
//! - 選んだフォルダは IndexedDB に覚え、次からは許可を確かめるだけで書ける
//! - web-sys ではまだ正式な型が無いので、名前で呼ぶ

use js_sys::{Function, Object, Promise, Reflect};
use paper_reader_shared::obsidian::{NoteFile, merge, merge_base};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

const DB: &str = "yomu-obsidian";
const STORE: &str = "folders";
const KEY: &str = "vault";

type JsResult = Result<JsValue, JsValue>;

fn get(v: &JsValue, key: &str) -> JsResult {
    Reflect::get(v, &JsValue::from_str(key))
}

/// `target.name(args…)` を呼ぶ。Promise なら待つ。
async fn call(target: &JsValue, name: &str, args: &[JsValue]) -> JsResult {
    let v = call_now(target, name, args)?;
    match v.dyn_into::<Promise>() {
        Ok(p) => JsFuture::from(p).await,
        Err(v) => Ok(v),
    }
}

fn call_now(target: &JsValue, name: &str, args: &[JsValue]) -> JsResult {
    let f: Function = get(target, name)?.dyn_into()?;
    f.apply(target, &args.iter().collect())
}

fn options(pairs: &[(&str, JsValue)]) -> JsValue {
    let o = Object::new();
    for (k, v) in pairs {
        let _ = Reflect::set(&o, &JsValue::from_str(k), v);
    }
    o.into()
}

fn window() -> JsResult {
    web_sys::window()
        .map(Into::into)
        .ok_or_else(|| JsValue::from_str("window がありません"))
}

/// フォルダに直接書けるブラウザーか。
pub fn supported() -> bool {
    window()
        .and_then(|w| get(&w, "showDirectoryPicker"))
        .is_ok_and(|f| f.is_function())
}

// ───────────── 覚えておく（IndexedDB） ─────────────

/// 要求（`onsuccess`・`onerror`）の終わりを待つ。
async fn finished(request: &JsValue) -> JsResult {
    let promise = Promise::new(&mut |ok, ng| {
        let r = request.clone();
        let done = Closure::once_into_js(move || {
            let v = get(&r, "result").unwrap_or(JsValue::UNDEFINED);
            let _ = ok.call1(&JsValue::NULL, &v);
        });
        let _ = Reflect::set(request, &"onsuccess".into(), &done);
        let _ = Reflect::set(request, &"onerror".into(), &ng);
    });
    JsFuture::from(promise).await
}

async fn store(mode: &str) -> JsResult {
    let idb = get(&window()?, "indexedDB")?;
    let request = call_now(&idb, "open", &[DB.into(), 1.into()])?;
    let r = request.clone();
    let make = Closure::once_into_js(move || {
        if let Ok(db) = get(&r, "result") {
            let _ = call_now(&db, "createObjectStore", &[STORE.into()]);
        }
    });
    Reflect::set(&request, &"onupgradeneeded".into(), &make)?;
    let db = finished(&request).await?;
    let tx = call_now(&db, "transaction", &[STORE.into(), mode.into()])?;
    call_now(&tx, "objectStore", &[STORE.into()])
}

async fn remembered() -> Option<JsValue> {
    let s = store("readonly").await.ok()?;
    let request = call_now(&s, "get", &[KEY.into()]).ok()?;
    let v = finished(&request).await.ok()?;
    v.is_object().then_some(v)
}

async fn remember(folder: &JsValue) {
    let saved = async {
        let s = store("readwrite").await?;
        let request = call_now(&s, "put", &[folder.clone(), KEY.into()])?;
        finished(&request).await
    };
    if saved.await.is_err() {
        // 覚えられなくても書ける（次にもう一度選んでもらう）
        log::warn!("Obsidian のフォルダを覚えられませんでした");
    }
}

// ───────────── 選ぶ・書く ─────────────

fn read_write() -> JsValue {
    options(&[("mode", "readwrite".into())])
}

/// 書くフォルダ。前に選んだものがあれば許可を確かめ、無ければ選んでもらう。やめたら None。
async fn folder(again: bool) -> Result<Option<JsValue>, String> {
    if !again && let Some(f) = remembered().await {
        let r = call(&f, "requestPermission", &[read_write()]).await;
        if r.is_ok_and(|v| v == "granted") {
            return Ok(Some(f));
        }
    }
    let w = window().map_err(|_| "フォルダを選べません")?;
    let ask = options(&[("mode", "readwrite".into()), ("id", DB.into())]);
    match call(&w, "showDirectoryPicker", &[ask]).await {
        Ok(f) => {
            remember(&f).await;
            Ok(Some(f))
        }
        Err(e) if get(&e, "name").is_ok_and(|n| n == "AbortError") => Ok(None),
        Err(_) => Err("フォルダを選べませんでした。もう一度押してください".into()),
    }
}

/// 書いた結果。
pub struct Written {
    /// 選んだフォルダの名前
    pub folder: String,
    pub files: usize,
    /// 利用者のものなので、触らなかったファイル
    pub kept: Vec<String>,
    /// 最初のノート（Obsidian で開く）
    pub first: String,
}

async fn write_one(root: &JsValue, file: &NoteFile) -> Result<bool, JsValue> {
    let create = options(&[("create", true.into())]);
    let mut dir = root.clone();
    let mut parts: Vec<&str> = file.path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    for p in parts {
        dir = call(&dir, "getDirectoryHandle", &[p.into(), create.clone()]).await?;
    }
    let handle = call(&dir, "getFileHandle", &[name.into(), create]).await?;
    let old = call(&handle, "getFile", &[]).await?;
    let old = call(&old, "text", &[])
        .await?
        .as_string()
        .unwrap_or_default();
    let merged = if name.ends_with(".base") {
        merge_base(&old, &file.text)
    } else {
        merge(&old, &file.text)
    };
    let Some(text) = merged else {
        return Ok(false);
    };
    if text != old {
        let out = call(&handle, "createWritable", &[]).await?;
        call(&out, "write", &[text.into()]).await?;
        call(&out, "close", &[]).await?;
    }
    Ok(true)
}

/// 保管庫に書く。`again` なら、フォルダを選び直す。やめたら None。
pub async fn write(files: &[NoteFile], again: bool) -> Result<Option<Written>, String> {
    let Some(root) = folder(again).await? else {
        return Ok(None);
    };
    let mut out = Written {
        folder: get(&root, "name")
            .ok()
            .and_then(|n| n.as_string())
            .unwrap_or_default(),
        files: 0,
        kept: Vec::new(),
        first: files.first().map(|f| f.path.clone()).unwrap_or_default(),
    };
    for f in files {
        match write_one(&root, f).await {
            Ok(true) => out.files += 1,
            Ok(false) => out.kept.push(f.path.clone()),
            Err(e) => {
                log::warn!("Obsidian に書けません: {e:?}");
                return Err(format!(
                    "「{}」を書けませんでした（{} 個は書きました）。フォルダの場所と空き容量を確かめてください",
                    f.path, out.files
                ));
            }
        }
    }
    Ok(Some(out))
}
