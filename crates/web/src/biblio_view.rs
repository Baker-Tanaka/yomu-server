//! 書誌の画面（題名・著者・掲載誌・DOI・文書番号）と、文献管理ソフト（Zotero など）との受け渡し。
//! PDF の一覧・読んでいる論文から開き、DOI を入れると残りの欄を埋める。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::biblio::{Biblio, BiblioKind, BiblioPut, clean_doi};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::closure::Closure;

use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Clone)]
struct Edit {
    key: String,
    biblio: Biblio,
    /// 著者（1 行に 1 人）
    authors: String,
    loading: bool,
    error: Option<String>,
}

thread_local! {
    static EDIT: RefCell<Option<Edit>> = const { RefCell::new(None) };
    static IMPORT: RefCell<Option<(bool, String)>> = const { RefCell::new(None) };
}

fn with_edit(key: &str, f: impl FnOnce(&mut Edit)) {
    EDIT.with(|e| {
        if let Some(e) = e.borrow_mut().as_mut().filter(|e| e.key == key) {
            f(e);
        }
    });
}

fn fill(e: &mut Edit, r: Result<Biblio, String>) {
    e.loading = false;
    match r {
        Ok(b) => {
            e.authors = b.authors.join("\n");
            e.biblio = b;
            e.error = None;
        }
        Err(m) => e.error = Some(m),
    }
}

/// 書誌の画面を開く。
pub fn open(ctx: &egui::Context, key: &str) {
    EDIT.with(|e| {
        *e.borrow_mut() = Some(Edit {
            key: key.to_string(),
            biblio: Biblio::default(),
            authors: String::new(),
            loading: true,
            error: None,
        });
    });
    let (ctx, key) = (ctx.clone(), key.to_string());
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_biblio(&key).await;
        with_edit(&key, |e| fill(e, r));
        ctx.request_repaint();
    });
}

fn lookup(ctx: &egui::Context, key: &str, doi: String) {
    with_edit(key, |e| e.loading = true);
    let (ctx, key) = (ctx.clone(), key.to_string());
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_doi(&doi).await.map(|i| i.biblio);
        with_edit(&key, |e| fill(e, r));
        ctx.request_repaint();
    });
}

fn save(ctx: &egui::Context, e: &Edit) {
    let mut biblio = e.biblio.clone();
    biblio.authors = e.authors.lines().map(str::to_string).collect();
    let req = BiblioPut {
        key: e.key.clone(),
        biblio,
    };
    with_edit(&e.key, |e| e.loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match crate::api::put_biblio(&req).await {
            Ok(_) => EDIT.with(|e| {
                let mut e = e.borrow_mut();
                if e.as_ref().is_some_and(|e| e.key == req.key) {
                    *e = None;
                }
            }),
            Err(m) => with_edit(&req.key, |e| {
                e.loading = false;
                e.error = Some(m);
            }),
        }
        ctx.request_repaint();
    });
}

/// 開いていれば書誌の画面を出す（毎フレーム呼ぶ）。
pub fn show(ctx: &egui::Context, p: &Palette) {
    let Some(mut e) = EDIT.with(|e| e.borrow().clone()) else {
        return;
    };
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("biblio_dialog")).show(ctx, |ui| {
        let screen = ui.ctx().content_rect();
        ui.set_width((screen.width() - 48.0).clamp(240.0, 520.0));
        close = theme::modal_header(ui, p, "書誌", true, "閉じる");
        egui::ScrollArea::vertical()
            .max_height(screen.height() - 160.0)
            .show(ui, |ui| {
                fields(ui, p, &mut e);
            });
        if let Some(m) = &e.error {
            ui.label(RichText::new(m).color(p.error));
        }
        ui.horizontal_wrapped(|ui| {
            let ready = !e.loading && !e.biblio.title.trim().is_empty();
            if theme::primary_button(ui, "保存", ready).clicked() {
                save(ui.ctx(), &e);
            }
            for (format, label) in [("bibtex", "BibTeX"), ("ris", "RIS")] {
                if theme::subtle_button(ui, label)
                    .on_hover_text("保存してある書誌を、この形式のファイルに書き出します")
                    .clicked()
                {
                    download(ui.ctx(), format, &e.key, "");
                }
            }
            if e.loading {
                ui.spinner();
            }
        });
    });
    if close || modal.should_close() {
        EDIT.with(|e| *e.borrow_mut() = None);
        return;
    }
    // 入力を残す（通信の状態は、待っている間に変わっているかもしれないので触らない）
    with_edit(&e.key, |cur| {
        if !cur.loading {
            cur.biblio = e.biblio;
            cur.authors = e.authors;
        }
    });
}

fn fields(ui: &mut egui::Ui, p: &Palette, e: &mut Edit) {
    let key = e.key.clone();
    let b = &mut e.biblio;
    ui.horizontal_wrapped(|ui| {
        for k in BiblioKind::ALL {
            ui.selectable_value(&mut b.kind, k, k.label());
        }
    });
    ui.label(RichText::new("DOI").size(theme::caption()).color(p.weak));
    ui.horizontal(|ui| {
        theme::add_text_edit(
            ui,
            TextField::singleline(&mut b.doi)
                .hint_text("10.1038/nature14539")
                .desired_width((ui.available_width() - 150.0).max(120.0)),
        );
        let doi = clean_doi(&b.doi);
        if ui
            .add_enabled(
                doi.is_some() && !e.loading,
                egui::Button::new("DOI から埋める"),
            )
            .on_hover_text("OpenAlex（外部のサイト）に DOI を送って書誌を引きます")
            .clicked()
            && let Some(doi) = doi
        {
            lookup(ui.ctx(), &key, doi);
        }
    });
    let (venue, number) = match b.kind {
        BiblioKind::Report => ("部署・発行元", "報告書の番号"),
        BiblioKind::Patent => ("出願人・特許庁", "公開番号・特許番号"),
        _ => ("掲載誌・会議", ""),
    };
    row(ui, p, "題名", &mut b.title);
    ui.label(
        RichText::new("著者（1 行に 1 人）")
            .size(theme::caption())
            .color(p.weak),
    );
    theme::add_text_edit(
        ui,
        TextField::multiline(&mut e.authors)
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    row(ui, p, venue, &mut b.venue);
    if number.is_empty() {
        row(ui, p, "巻", &mut b.volume);
        row(ui, p, "号", &mut b.issue);
        row(ui, p, "ページ", &mut b.pages);
    } else {
        row(ui, p, number, &mut b.number);
    }
    row(ui, p, "年", &mut b.year);
    row(ui, p, "URL", &mut b.url);
}

fn row(ui: &mut egui::Ui, p: &Palette, label: &str, value: &mut String) {
    ui.label(RichText::new(label).size(theme::caption()).color(p.weak));
    theme::add_text_edit(
        ui,
        TextField::singleline(value)
            .id_salt(label)
            .desired_width(f32::INFINITY),
    );
}

fn download(ctx: &egui::Context, format: &str, key: &str, tag: &str) {
    ctx.open_url(egui::OpenUrl::same_tab(crate::api::references_url(
        format, key, tag,
    )));
}

/// マイライブラリの「文献管理ソフトと受け渡し」。`tag` は絞り込んでいるタグ（1 つだけのとき）。
pub fn exchange_menu(ui: &mut egui::Ui, p: &Palette, tag: Option<&str>) {
    ui.menu_button("文献の書き出し・読み込み", |ui| {
        ui.set_min_width(260.0);
        ui.label(
            RichText::new("Zotero・Mendeley・EndNote などと受け渡しできます")
                .size(theme::caption())
                .color(p.weak),
        );
        let scope = tag.map_or("すべて".to_string(), |t| format!("タグ「{t}」"));
        for (format, label) in [("bibtex", "BibTeX"), ("ris", "RIS")] {
            if ui.button(format!("{scope}を {label} で書き出す")).clicked() {
                download(ui.ctx(), format, "", tag.unwrap_or(""));
                ui.close();
            }
        }
        ui.separator();
        if ui
            .button("BibTeX・RIS を読み込む…")
            .on_hover_text("arXiv の論文は論文として、ほかは DOI のページとして登録します")
            .clicked()
        {
            if let Err(e) = pick(ui.ctx()) {
                IMPORT.with(|i| *i.borrow_mut() = Some((false, e)));
            }
            ui.close();
        }
    });
    if let Some((ok, m)) = IMPORT.with(|i| i.borrow().clone()) {
        ui.label(
            RichText::new(m)
                .size(theme::caption())
                .color(if ok { p.ok } else { p.error }),
        );
    }
}

/// ファイルを選ばせて送る。
fn pick(ctx: &egui::Context) -> Result<(), String> {
    const FAILED: &str = "ファイルを選べません";
    let doc = web_sys::window().and_then(|w| w.document()).ok_or(FAILED)?;
    let input: web_sys::HtmlInputElement = doc
        .create_element("input")
        .map_err(|_| FAILED)?
        .dyn_into()
        .map_err(|_| FAILED)?;
    input.set_type("file");
    input.set_accept(".bib,.bibtex,.ris,.txt,text/plain");
    let _ = input.style().set_property("display", "none");
    doc.body()
        .ok_or(FAILED)?
        .append_child(&input)
        .map_err(|_| FAILED)?;
    let on_change = {
        let (input, ctx) = (input.clone(), ctx.clone());
        Closure::once_into_js(move || {
            let file = input.files().and_then(|l| l.get(0));
            input.remove();
            let Some(file) = file else { return };
            IMPORT.with(|i| *i.borrow_mut() = Some((true, "読み込み中…".into())));
            wasm_bindgen_futures::spawn_local(async move {
                let message = match crate::api::import_references(&file).await {
                    Ok(r) if r.skipped.is_empty() => {
                        (true, format!("{} 件を登録しました", r.added))
                    }
                    Ok(r) => (
                        true,
                        format!(
                            "{} 件を登録しました。{} 件は DOI も URL も無いので登録していません（{}）",
                            r.added,
                            r.skipped.len(),
                            r.skipped
                                .iter()
                                .take(3)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join("、")
                        ),
                    ),
                    Err(e) => (false, e),
                };
                IMPORT.with(|i| *i.borrow_mut() = Some(message));
                crate::mylib_view::mark_stale();
                ctx.request_repaint();
            });
        })
    };
    let on_cancel = {
        let input = input.clone();
        Closure::once_into_js(move || input.remove())
    };
    for (event, f) in [("change", &on_change), ("cancel", &on_cancel)] {
        input
            .add_event_listener_with_callback(event, f.unchecked_ref())
            .map_err(|_| FAILED)?;
    }
    input.click();
    Ok(())
}
