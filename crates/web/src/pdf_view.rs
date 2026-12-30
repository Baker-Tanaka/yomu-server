//! アップロードした PDF の一覧（検索タブ・ライブラリの「📄 PDF」）とアップロード。
//! 左ペインへの表示は pdf_app.rs（描画は Rust の hayro。pdf_engine.rs の Worker で動く）。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::pdf::{PdfItem, PdfListResponse};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, HtmlElement, HtmlInputElement};

use crate::state::SharedRef;
use crate::theme::{self, MarkButton as _, Palette};

#[derive(Default)]
struct ListState {
    list: Option<PdfListResponse>,
    loading: bool,
    stale: bool,
    busy: bool,
    /// まとめてアップロード中の進み具合（送り終えた数, 全体の数, 送っているファイル名）
    progress: Option<(u32, u32, String)>,
    message: Option<(bool, String)>,
    /// 題名を変えている PDF と、入力中の題名
    renaming: Option<(i64, String)>,
}

thread_local! {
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

fn document() -> Result<Document, String> {
    web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| "document が取得できません".to_string())
}

fn create<T: JsCast>(doc: &Document, tag: &str) -> Result<T, String> {
    doc.create_element(tag)
        .map_err(|e| js_error(&e))?
        .dyn_into::<T>()
        .map_err(|_| format!("{tag} を作れません"))
}

fn set_style(el: &HtmlElement, name: &str, value: &str) {
    let _ = el.style().set_property(name, value);
}

// ───────────── アップロード ─────────────

/// まとめてアップロードした結果
struct UploadResult {
    items: Vec<PdfItem>,
    /// できなかったファイル（ファイル名, 理由）
    errors: Vec<(String, String)>,
}

/// 結果の知らせ（成功か, 文言）。失敗が 1 つでもあれば失敗の色にし、どのファイルが何で失敗したかを並べる。
fn upload_message(r: &UploadResult) -> Option<(bool, String)> {
    if r.errors.is_empty() {
        // 1 つだけならそのまま開くので知らせない
        return (r.items.len() > 1)
            .then(|| (true, format!("{} 件アップロードしました", r.items.len())));
    }
    let mut m = if r.items.is_empty() {
        "アップロードできませんでした".to_string()
    } else {
        format!(
            "{} 件アップロードし、{} 件はできませんでした",
            r.items.len(),
            r.errors.len()
        )
    };
    for (name, error) in &r.errors {
        m.push_str(&format!("\n・{name}: {error}"));
    }
    Some((false, m))
}

/// ファイルを選ぶ画面を出してアップロードする（複数選べる。1 つずつ順に送る）。
/// ファイルを選ぶ画面は押した操作の中で開く必要があるので、ボタンを押したフレームで同期に開く。
fn upload(shared: &SharedRef, ctx: &egui::Context) {
    with_list(|l| l.message = None);
    if let Err(e) = pick_files(shared, ctx) {
        with_list(|l| l.message = Some((false, e)));
    }
}

fn pick_files(shared: &SharedRef, ctx: &egui::Context) -> Result<(), String> {
    let doc = document()?;
    let body = doc.body().ok_or("body がありません")?;
    let input: HtmlInputElement = create(&doc, "input")?;
    input.set_type("file");
    input.set_accept("application/pdf,.pdf");
    input.set_multiple(true);
    set_style(&input, "display", "none");
    body.append_child(&input).map_err(|e| js_error(&e))?;

    // change か cancel のどちらか一方が来るので、それぞれ 1 回きりの関数にする
    let on_change = {
        let input = input.clone();
        let shared = shared.clone();
        let ctx = ctx.clone();
        Closure::once_into_js(move || {
            let files: Vec<web_sys::File> = input
                .files()
                .map(|list| (0..list.length()).filter_map(|i| list.get(i)).collect())
                .unwrap_or_default();
            input.remove();
            if !files.is_empty() {
                wasm_bindgen_futures::spawn_local(upload_files(shared, ctx, files));
            }
        })
    };
    let on_cancel = {
        let input = input.clone();
        Closure::once_into_js(move || input.remove())
    };
    input
        .add_event_listener_with_callback("change", on_change.unchecked_ref())
        .map_err(|e| js_error(&e))?;
    input
        .add_event_listener_with_callback("cancel", on_cancel.unchecked_ref())
        .map_err(|e| js_error(&e))?;
    input.click();
    Ok(())
}

/// 選んだ PDF を 1 つずつ送る（サーバーと保存領域に負担をかけないよう、まとめては送らない）。
async fn upload_files(shared: SharedRef, ctx: egui::Context, files: Vec<web_sys::File>) {
    let total = files.len() as u32;
    let mut result = UploadResult {
        items: Vec::new(),
        errors: Vec::new(),
    };
    for (i, file) in files.iter().enumerate() {
        // 進み具合（何件目か）を一覧に出す
        with_list(|l| {
            l.busy = true;
            l.progress = (total > 1).then(|| (i as u32, total, file.name()));
        });
        ctx.request_repaint();
        match crate::api::upload_pdf(file).await {
            Ok(item) => result.items.push(item),
            Err(e) => result.errors.push((file.name(), e)),
        }
    }
    let message = upload_message(&result);
    with_list(|l| {
        l.busy = false;
        l.progress = None;
        l.stale = true;
        if message.is_some() {
            l.message = message;
        }
    });
    // 1 つだけアップロードしたらそのまま開く（まとめてなら一覧に残す）
    if result.items.len() == 1
        && result.errors.is_empty()
        && let Some(item) = result.items.pop()
    {
        crate::state::open_pdf(&shared, &ctx, item);
    }
    ctx.request_repaint();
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

enum Action {
    Open(PdfItem),
    Rename(i64, String),
    Delete(i64),
    /// 論文グラフのツリーに入れる
    ToGraph(PdfItem),
    /// 全員に公開する
    Publish(PdfItem),
    /// 公開を取り消す（共有の番号）
    Unpublish(i64),
}

fn mb(bytes: i64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// 検索タブの「📄 PDF」。
pub fn list_ui(shared: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    if with_list(|l| l.stale && !l.loading) {
        refresh(&ctx);
    }
    let mut action = None;
    // 自分が全員に公開している PDF（共有キー → 共有の番号）
    if !shared.borrow().library.shares_loaded {
        crate::library_view::refresh_shares(shared, &ctx);
    }
    let published: std::collections::HashMap<String, i64> = shared
        .borrow()
        .library
        .shares
        .iter()
        .filter(|e| e.mine && e.listed && e.kind == paper_reader_shared::publish::PublishKind::Pdf)
        .map(|e| (e.ref_id.clone(), e.id))
        .collect();
    let (busy, progress) = with_list(|l| (l.busy, l.progress.clone()));
    ui.horizontal_wrapped(|ui| {
        if theme::primary_button(ui, "＋ PDF をアップロード", !busy)
            .on_hover_text("複数の PDF をまとめて選べます")
            .clicked()
        {
            upload(shared, &ctx);
        }
        if busy {
            ui.spinner();
            let text = match &progress {
                Some((done, total, name)) => {
                    format!("アップロード中… {} / {}（{name}）", done + 1, total)
                }
                None => "アップロード中…".to_string(),
            };
            ui.label(RichText::new(text).color(p.weak));
        }
    });
    with_list(|l| {
        if let Some(list) = &l.list {
            ui.label(
                RichText::new(format!(
                    "1 つ {} まで・保存領域 {} / {}（全員の合計）。アップロードした PDF は自分だけが見られます（「\u{E4D6} 公開する」で公開したものを除く）",
                    mb(list.file_max_bytes),
                    mb(list.used_bytes),
                    mb(list.store_max_bytes)
                ))
                .small()
                .color(p.weak),
            );
            // 上限に近いときは、何が起きるかを文言で知らせる（自動では消さない）
            if list.store_max_bytes > 0 && list.used_bytes * 10 >= list.store_max_bytes * 8 {
                ui.label(
                    RichText::new(
                        "\u{E4E0} 保存領域が 8 割を超えました。いっぱいになると新しい PDF を保存できません（保存済みの PDF は自動では削除しません）。Webアプリのアドミンに PDF_STORE_MAX_MB を増やしてもらうか、要らない PDF を削除してください",
                    )
                    .small()
                    .color(p.error),
                );
            }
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
                        theme::add_text_edit(
                            ui,
                            crate::text_field::TextField::singleline(title).desired_width(220.0),
                        );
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
                    .mark_button()
                    .on_hover_text("開く")
                    .clicked()
                {
                    action = Some(Action::Open(item.clone()));
                }
                crate::mylib_view::tag_row(
                    ui,
                    p,
                    &paper_reader_shared::mylib::pdf_tag_key(&item.share_key),
                );
                if let Some(t) = item.expires_at {
                    theme::chip(
                        ui,
                        &format!("共有の期限 {}", crate::app::format_time(t)),
                        p.weak,
                        p.accent_soft,
                    )
                    .on_hover_text("期限が過ぎると開けなくなります（付箋とメモは残ります）");
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}・{}", item.filename, mb(item.size)))
                            .small()
                            .color(p.weak),
                    );
                    if published.contains_key(item.share_key.as_str()) {
                        theme::chip(ui, "\u{E4D6} 公開中", p.ok, p.ok.gamma_multiply(0.15))
                            .on_hover_text("論文ライブラリの「共有」に並んでいます");
                    }
                });
                let key = paper_reader_shared::mylib::pdf_tag_key(&item.share_key);
                ui.horizontal_wrapped(|ui| {
                    if theme::primary_button(ui, "読む", true).clicked() {
                        action = Some(Action::Open(item.clone()));
                    }
                    crate::sheaf_view::paper_menu(ui, &key, &item.title, &[]);
                    theme::more_menu(ui, |ui| {
                        crate::mylib_view::mine_button(ui, p, &key, &item.title, &[]);
                        if ui.button("題名を変える").clicked() {
                            l.renaming = Some((item.id, item.title.clone()));
                            ui.close();
                        }
                        if ui
                            .button("書誌…")
                            .on_hover_text("題名・著者・DOI や、報告書・特許の番号を付けます")
                            .clicked()
                        {
                            crate::biblio_view::open(ui.ctx(), &key);
                            ui.close();
                        }
                        match published.get(item.share_key.as_str()) {
                            Some(&share_id) => {
                                if ui
                                    .button("公開を取り消す")
                                    .on_hover_text(
                                        "一覧から外し、新しく開けないようにします（すでに開いた人の手元の PDF は消えません）",
                                    )
                                    .clicked()
                                {
                                    action = Some(Action::Unpublish(share_id));
                                    ui.close();
                                }
                            }
                            None => {
                                if ui
                                    .button("\u{E4D6} 公開する…")
                                    .on_hover_text(
                                        "「共有された論文」に、あなたの名前で並べます。全員か、選んだ共有グループだけに公開できます。あとで取り消せます",
                                    )
                                    .clicked()
                                {
                                    action = Some(Action::Publish(item.clone()));
                                    ui.close();
                                }
                            }
                        }
                        if ui
                            .button("論文グラフに追加")
                            .on_hover_text("いま選んでいるツリーのいちばん上に入れます")
                            .clicked()
                        {
                            action = Some(Action::ToGraph(item.clone()));
                            ui.close();
                        }
                        if theme::confirm_delete_button(
                            ui,
                            ("pdf_delete", item.id),
                            "削除",
                            "この PDF を削除します。付箋と見た論文の記録も消え、公開・リンクの共有は取り消されます（すでに開いた人の手元の PDF は消えません）。元に戻せません。",
                            true,
                        ) {
                            action = Some(Action::Delete(item.id));
                            ui.close();
                        }
                    });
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
            {
                // 読んでいる論文の題名と「続きから」も、すぐ新しい題名にする
                let mut s = shared.borrow_mut();
                let of = format!("pdf-{id}");
                if let crate::state::PaperStatus::Loaded {
                    id, title: shown, ..
                } = &mut s.paper
                    && *id == of
                {
                    *shown = title.clone();
                }
                s.trail.rename(&of, &title);
                s.papers_stale = true;
            }
            spawn_update(&ctx, async move {
                crate::api::rename_pdf(id, &title).await.map(|_| ())
            });
        }
        Some(Action::Delete(id)) => {
            spawn_update(&ctx, async move { crate::api::delete_pdf(id).await });
            // 消した PDF の公開はサーバーが取り消すので、共有の一覧も読み直す
            shared.borrow_mut().library.shares_loaded = false;
        }
        Some(Action::ToGraph(item)) => {
            crate::library_view::put_node(
                shared,
                &ctx,
                paper_reader_shared::library::LibraryPut {
                    paper_id: paper_reader_shared::mylib::pdf_tag_key(&item.share_key),
                    parent_id: None,
                    title: item.title.clone(),
                    authors: Vec::new(),
                    summary: String::new(),
                    tree_id: 0,
                },
            );
            with_list(|l| {
                l.message = Some((
                    true,
                    "論文グラフのツリーに加えています（「Sheaf」の「論文グラフと系統図」で確かめられます）".into(),
                ))
            });
        }
        Some(Action::Publish(item)) => {
            crate::publish_dialog::open(paper_reader_shared::publish::SharePut {
                kind: paper_reader_shared::publish::PublishKind::Pdf,
                ref_id: item.share_key,
                title: item.title,
                authors: vec![],
                note: String::new(),
                listed: true,
                groups: vec![],
                days: None,
                meta_only: false,
            })
        }
        Some(Action::Unpublish(id)) => crate::library_view::unpublish(shared, &ctx, id),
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
