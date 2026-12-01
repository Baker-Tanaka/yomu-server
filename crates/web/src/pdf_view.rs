//! アップロードした PDF: 一覧（検索タブの「📄 PDF」）と、左ペインへの表示（assets/pdf_view.js と PDF.js）。
//!
//! PDF の一覧を開くまで pdf_view.js は読み込まない。PDF.js は PDF を開くときに読み込む。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use js_sys::{Array, Function, Promise, Reflect};
use paper_reader_shared::pdf::{PdfItem, PdfListResponse};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::state::SharedRef;
use crate::theme::{self, Palette};

const GLUE_URL: &str = "/pdf_view.js";

#[derive(Default)]
struct ListState {
    list: Option<PdfListResponse>,
    loading: bool,
    stale: bool,
    busy: bool,
    message: Option<(bool, String)>,
    /// 題名を変えている PDF と、入力中の題名
    renaming: Option<(i64, String)>,
    /// 削除を確かめている PDF
    confirm_delete: Option<i64>,
}

thread_local! {
    static GLUE: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static LIST: RefCell<ListState> = RefCell::new(ListState { stale: true, ..Default::default() });
}

fn with_list<R>(f: impl FnOnce(&mut ListState) -> R) -> R {
    LIST.with(|l| f(&mut l.borrow_mut()))
}

/// PDF の一覧を次に表示するときに読み直す（サーバーが論文の PDF を取ってきて保存したときなど）。
pub fn mark_list_stale() {
    with_list(|l| l.stale = true);
}

fn js_error(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|err| String::from(err.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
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
        .map_err(|e| format!("PDF の部品を読めません: {}", js_error(&e)))?;
    GLUE.with(|g| *g.borrow_mut() = Some(module.clone()));
    Ok(module)
}

fn call_sync(module: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let f: Function = Reflect::get(module, &JsValue::from_str(name))
        .map_err(|e| js_error(&e))?
        .dyn_into()
        .map_err(|_| format!("pdf_view.js に {name} がありません"))?;
    let args: Array = args.iter().collect();
    f.apply(&JsValue::NULL, &args).map_err(|e| js_error(&e))
}

async fn await_value(v: JsValue) -> Result<JsValue, String> {
    match v.dyn_into::<Promise>() {
        Ok(p) => JsFuture::from(p).await.map_err(|e| js_error(&e)),
        Err(v) => Ok(v),
    }
}

/// `url` の PDF を #paper に描く。ページ数を返す。
pub async fn open(url: &str) -> Result<u32, String> {
    let module = glue().await?;
    let v = await_value(call_sync(&module, "open", &[JsValue::from_str(url)])?).await?;
    Ok(v.as_f64().unwrap_or(0.0) as u32)
}

/// 表示中の PDF を閉じる（pdf_view.js を読み込んでいなければ何もしない）。
pub fn close() {
    if let Some(module) = GLUE.with(|g| g.borrow().clone())
        && let Err(e) = call_sync(&module, "close", &[])
    {
        log::warn!("PDF を閉じられません: {e}");
    }
}

/// ファイルを選ぶ画面を出してアップロードする。ファイルを選ぶ画面は押した操作の中で開く必要があるので、
/// pdf_view.js は一覧を出したときに先に読んでおく。
fn upload(shared: &SharedRef, ctx: &egui::Context) {
    let Some(module) = GLUE.with(|g| g.borrow().clone()) else {
        with_list(|l| l.message = Some((false, "準備中です。もう一度押してください".into())));
        return;
    };
    let promise = match call_sync(&module, "pickAndUpload", &[]) {
        Ok(p) => p,
        Err(e) => {
            with_list(|l| l.message = Some((false, e)));
            return;
        }
    };
    with_list(|l| {
        l.busy = true;
        l.message = None;
    });
    let shared = shared.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = await_value(promise).await;
        let opened = match result {
            Ok(v) if v.is_null() || v.is_undefined() => None,
            Ok(v) => {
                let parsed: Result<PdfItem, String> = js_sys::JSON::stringify(&v)
                    .map_err(|e| js_error(&e))
                    .and_then(|s| {
                        serde_json::from_str(&String::from(s)).map_err(|e| e.to_string())
                    });
                match parsed {
                    Ok(item) => Some(item),
                    Err(e) => {
                        with_list(|l| l.message = Some((false, e)));
                        None
                    }
                }
            }
            Err(e) => {
                with_list(|l| l.message = Some((false, e)));
                None
            }
        };
        with_list(|l| {
            l.busy = false;
            l.stale = true;
        });
        // アップロードしたらそのまま開く
        if let Some(item) = opened {
            crate::state::open_pdf(&shared, &ctx, item);
        }
        ctx.request_repaint();
    });
}

fn refresh(ctx: &egui::Context) {
    with_list(|l| {
        l.loading = true;
        l.stale = false;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_pdfs().await;
        with_list(|l| {
            l.loading = false;
            match r {
                Ok(list) => l.list = Some(list),
                Err(e) => l.message = Some((false, e)),
            }
        });
        ctx.request_repaint();
    });
}

fn preload(ctx: &egui::Context) {
    if GLUE.with(|g| g.borrow().is_some()) {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = glue().await {
            with_list(|l| l.message = Some((false, e)));
        }
        ctx.request_repaint();
    });
}

enum Action {
    Open(PdfItem),
    Rename(i64, String),
    Delete(i64),
}

fn mb(bytes: i64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// 検索タブの「📄 PDF」。
pub fn list_ui(shared: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    preload(&ctx);
    if with_list(|l| l.stale && !l.loading) {
        refresh(&ctx);
    }
    let mut action = None;
    let busy = with_list(|l| l.busy);
    ui.horizontal_wrapped(|ui| {
        if theme::primary_button(ui, "＋ PDF をアップロード", !busy).clicked() {
            upload(shared, &ctx);
        }
        if busy {
            ui.spinner();
            ui.label(RichText::new("アップロード中…").color(p.weak));
        }
    });
    with_list(|l| {
        if let Some(list) = &l.list {
            ui.label(
                RichText::new(format!(
                    "1 つ {} まで・保存領域 {} / {}（全員の合計）。アップロードした PDF は自分だけが見られます",
                    mb(list.file_max_bytes),
                    mb(list.used_bytes),
                    mb(list.store_max_bytes)
                ))
                .small()
                .color(p.weak),
            );
        }
        if let Some((ok, m)) = &l.message {
            ui.label(RichText::new(m).color(if *ok { p.ok } else { p.error }));
        }
        ui.add_space(6.0);
        let items = l.list.as_ref().map(|x| x.items.clone()).unwrap_or_default();
        if items.is_empty() {
            if l.loading {
                ui.spinner();
            } else if l.list.is_some() {
                ui.label(
                    RichText::new(
                        "まだ PDF はありません。アップロードすると、本文の語や文を選んで辞書・解説を使えます",
                    )
                    .color(p.weak),
                );
            }
            return;
        }
        for item in items {
            theme::card(ui, |ui| {
                if let Some((id, title)) = l.renaming.as_mut().filter(|(id, _)| *id == item.id) {
                    let id = *id;
                    let mut cancel = false;
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(title).desired_width(220.0));
                        if ui.button("保存").clicked() {
                            action = Some(Action::Rename(id, title.clone()));
                        }
                        cancel = ui.button("やめる").clicked();
                    });
                    if cancel {
                        l.renaming = None;
                    }
                } else if ui
                    .add(
                        egui::Label::new(RichText::new(&item.title).strong().color(p.strong))
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("開く")
                    .clicked()
                {
                    action = Some(Action::Open(item.clone()));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}・{}", item.filename, mb(item.size)))
                            .small()
                            .color(p.weak),
                    );
                    if ui.small_button("開く").clicked() {
                        action = Some(Action::Open(item.clone()));
                    }
                    if ui.small_button("題名を変える").clicked() {
                        l.renaming = Some((item.id, item.title.clone()));
                    }
                    if l.confirm_delete == Some(item.id) {
                        if ui
                            .small_button(RichText::new("本当に消す").color(p.error))
                            .clicked()
                        {
                            action = Some(Action::Delete(item.id));
                            l.confirm_delete = None;
                        }
                        if ui.small_button("やめる").clicked() {
                            l.confirm_delete = None;
                        }
                    } else if ui.small_button("削除").clicked() {
                        l.confirm_delete = Some(item.id);
                    }
                });
            });
            ui.add_space(4.0);
        }
    });
    match action {
        None => {}
        Some(Action::Open(item)) => crate::state::open_pdf(shared, &ctx, item),
        Some(Action::Rename(id, title)) => {
            with_list(|l| l.renaming = None);
            spawn_update(&ctx, async move {
                crate::api::rename_pdf(id, &title).await.map(|_| ())
            });
        }
        Some(Action::Delete(id)) => {
            spawn_update(&ctx, async move { crate::api::delete_pdf(id).await });
        }
    }
}

fn spawn_update(
    ctx: &egui::Context,
    fut: impl std::future::Future<Output = Result<(), String>> + 'static,
) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = fut.await;
        with_list(|l| {
            l.message = r.err().map(|e| (false, e));
            l.stale = true;
        });
        ctx.request_repaint();
    });
}
