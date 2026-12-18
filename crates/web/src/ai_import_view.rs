//! 論文ライブラリの「✨ AI から取り込む」（#97）。生成 AI が調べた論文を、経緯（AI と調べもの）の消えない印つきで取り込む。
//!
//! - ファイルから: AI の名前と調べものを入れると、形を守らせるプロンプトを出す（コピーして生成 AI に渡す）。
//!   返ってきた JSON（か、`manifest.json` と PDF の ZIP）を選ぶと取り込み、論文ごとの結果を出す
//! - Claude Code と連携: 連携トークンを作り（中身は 1 度だけ見せる）、環境変数に入れる手順と、Claude Code に渡すプロンプトを出す。
//!   プロンプトにはトークンの中身を書かない

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::ai_import::{
    ImportResult, ImportTokenInfo, ImportTokenPut, MAX_AI_NAME_CHARS, MAX_PURPOSE_CHARS, TOKEN_ENV,
    claude_code_prompt, import_prompt,
};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::theme::{self, Palette};

struct View {
    ai: String,
    purpose: String,
    busy: bool,
    result: Option<Result<ImportResult, String>>,
    tokens: Option<Vec<ImportTokenInfo>>,
    tokens_loading: bool,
    token_error: Option<String>,
    new_label: String,
    /// 作ったばかりのトークン（この画面を離れるまで見せる）
    created: Option<String>,
    /// 系統図（XML）も作らせる（プロンプトに書き方を足す。既定はオン）
    with_lineage: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            ai: "ChatGPT".into(),
            purpose: String::new(),
            busy: false,
            result: None,
            tokens: None,
            tokens_loading: false,
            token_error: None,
            new_label: "Claude Code".into(),
            created: None,
            with_lineage: true,
        }
    }
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

fn with<R>(f: impl FnOnce(&mut View) -> R) -> R {
    VIEW.with(|v| f(&mut v.borrow_mut()))
}

/// ページの中身。
pub fn page(ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    let mut lineage = with(|v| v.with_lineage);
    ui.checkbox(&mut lineage, "🌳 系統図（XML）も作らせる")
        .on_hover_text(
            "プロンプトに系統図の XML の書き方を足し、調べた論文の系譜を作らせます。取り込むと論文ライブラリの「🕸 論文グラフ」→「🌳 系統図」に入ります。外すと論文だけを調べさせます",
        );
    with(|v| v.with_lineage = lineage);
    ui.add_space(6.0);
    file_section(ui, p, &ctx);
    ui.add_space(12.0);
    claude_section(ui, p, &ctx);
}

// ───────────── ファイルから ─────────────

fn file_section(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    theme::card(ui, |ui| {
        theme::section_title(ui, "📄 生成 AI の結果（JSON・ZIP）を取り込む");
        ui.label(
            RichText::new(
                "1. AI の名前と調べものを入れる　2. 出てきたプロンプトをコピーして生成 AI に渡す　3. 返ってきた JSON（PDF を添えるなら manifest.json と PDF の ZIP）を選ぶ",
            )
            .size(12.0)
            .color(p.weak),
        );
        ui.add_space(6.0);
        let (mut ai, mut purpose) = with(|v| (v.ai.clone(), v.purpose.clone()));
        egui::Grid::new("ai_import_inputs")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label("AI の名前");
                theme::add_text_edit(
                    ui,
                    egui::TextEdit::singleline(&mut ai)
                        .hint_text("ChatGPT・Gemini など")
                        .char_limit(MAX_AI_NAME_CHARS)
                        .desired_width(240.0),
                );
                ui.end_row();
                ui.label("調べもの");
                theme::add_text_edit(
                    ui,
                    egui::TextEdit::singleline(&mut purpose)
                        .hint_text("例: 3D プリンターの技術調査")
                        .char_limit(MAX_PURPOSE_CHARS)
                        .desired_width(f32::INFINITY),
                );
                ui.end_row();
            });
        with(|v| {
            v.ai = ai.clone();
            v.purpose = purpose.clone();
        });
        let ready = !ai.trim().is_empty() && !purpose.trim().is_empty();
        if !ready {
            ui.label(
                RichText::new("AI の名前と調べものを入れると、プロンプトが出ます（取り込んだ論文に消えない印として残ります）")
                    .size(12.0)
                    .color(p.weak),
            );
        } else {
            let prompt = import_prompt(ai.trim(), purpose.trim(), with(|v| v.with_lineage));
            prompt_box(
                ui,
                p,
                ctx,
                "ai_import_prompt",
                &prompt,
                "📋 プロンプトをコピー",
            );
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let busy = with(|v| v.busy);
            if theme::primary_button(ui, "📂 JSON・ZIP を選んで取り込む", !busy)
                .on_hover_text(
                    "生成 AI が出した JSON か、manifest.json と PDF をまとめた ZIP を選びます",
                )
                .clicked()
                && let Err(e) = pick_file(ctx)
            {
                with(|v| v.result = Some(Err(e)));
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new("取り込んでいます…").color(p.weak));
            }
        });
        result_view(ui, p);
    });
}

/// プロンプトを読める形で出し、コピーのボタンを付ける。
fn prompt_box(
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
    id: &str,
    text: &str,
    copy_label: &str,
) {
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(220.0)
                .show(ui, |ui| {
                    ui.label(RichText::new(text).monospace().size(11.5).color(p.text));
                });
        });
    if theme::subtle_button(ui, copy_label).clicked() {
        ctx.copy_text(text.to_string());
    }
}

fn result_view(ui: &mut egui::Ui, p: &Palette) {
    let Some(result) = with(|v| v.result.clone()) else {
        return;
    };
    ui.add_space(6.0);
    match result {
        Err(e) => {
            ui.label(RichText::new(e).color(p.error));
        }
        Ok(r) => {
            ui.label(
                RichText::new(format!(
                    "{} 件を取り込みました（{} 件中）。マイライブラリ・PDF で、✨ の印つきで見られます",
                    r.imported,
                    r.items.len()
                ))
                .strong()
                .color(p.ok),
            );
            for item in &r.items {
                let (mark, color) = if item.ok {
                    ("✔", p.ok)
                } else {
                    ("✖", p.error)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(mark).color(color));
                    ui.label(RichText::new(&item.title).size(12.5).color(p.text));
                    ui.label(RichText::new(&item.message).size(11.5).color(p.weak));
                });
            }
            if let Some(l) = &r.lineage {
                ui.add_space(4.0);
                if l.ok {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("🌳 系統図「{}」を作りました", l.title))
                                .color(p.ok),
                        );
                        if let Some(id) = l.id
                            && theme::subtle_button(ui, "🌳 系統図を見る").clicked()
                        {
                            crate::lineage_view::open_chart(ui.ctx(), id);
                            OPEN_GRAPH.with(|c| c.set(true));
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(format!("🌳 系統図は取り込めませんでした: {}", l.message))
                            .size(12.5)
                            .color(p.error),
                    );
                }
            }
        }
    }
}

thread_local! {
    /// 「🌳 系統図を見る」を押した（論文ライブラリが論文グラフに切り替える）
    static OPEN_GRAPH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 「🌳 系統図を見る」を押したか（1 回だけ true）。
pub fn take_open_graph() -> bool {
    OPEN_GRAPH.with(|c| c.replace(false))
}

/// JSON・ZIP を 1 つ選ばせて取り込む。
fn pick_file(ctx: &egui::Context) -> Result<(), String> {
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("document がありません")?;
    let body = doc.body().ok_or("body がありません")?;
    let input: web_sys::HtmlInputElement = doc
        .create_element("input")
        .map_err(|_| "入力欄を作れません")?
        .dyn_into()
        .map_err(|_| "入力欄を作れません")?;
    input.set_type("file");
    input.set_accept(".json,.zip,application/json,application/zip");
    let _ = input.style().set_property("display", "none");
    body.append_child(&input)
        .map_err(|_| "入力欄を置けません")?;
    let on_change = {
        let input = input.clone();
        let ctx = ctx.clone();
        Closure::once_into_js(move || {
            let file = input.files().and_then(|l| l.get(0));
            input.remove();
            if let Some(file) = file {
                with(|v| {
                    v.busy = true;
                    v.result = None;
                });
                ctx.request_repaint();
                wasm_bindgen_futures::spawn_local(async move {
                    let result = crate::api::post_import(&file).await;
                    if result.is_ok() {
                        crate::mylib_view::mark_stale();
                        crate::pdf_view::mark_list_stale();
                    }
                    with(|v| {
                        v.busy = false;
                        v.result = Some(result);
                    });
                    ctx.request_repaint();
                });
            }
        })
    };
    let on_cancel = {
        let input = input.clone();
        Closure::once_into_js(move || input.remove())
    };
    input
        .add_event_listener_with_callback("change", on_change.unchecked_ref())
        .map_err(|_| "ファイルの選択を待てません")?;
    input
        .add_event_listener_with_callback("cancel", on_cancel.unchecked_ref())
        .map_err(|_| "ファイルの選択を待てません")?;
    input.click();
    Ok(())
}

// ───────────── Claude Code と連携 ─────────────

fn claude_section(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    ensure_tokens(ctx);
    theme::card(ui, |ui| {
        theme::section_title(ui, "💻 Claude Code と連携する");
        ui.label(
            RichText::new(
                "連携トークンを作って Claude Code の環境変数に入れると、Claude Code が調べた論文をこのサーバーに直接登録できます。\
                 トークンでできるのは論文の取り込みだけです。要らなくなったら消してください",
            )
            .size(12.0)
            .color(p.weak),
        );
        ui.add_space(6.0);
        token_list(ui, p, ctx);
        ui.add_space(6.0);
        let mut label = with(|v| v.new_label.clone());
        ui.horizontal_wrapped(|ui| {
            theme::add_text_edit(
                ui,
                egui::TextEdit::singleline(&mut label)
                    .hint_text("トークンの名前")
                    .char_limit(40)
                    .desired_width(180.0),
            );
            if theme::primary_button(ui, "＋ 連携トークンを作る", true).clicked() {
                create_token(ctx, label.clone());
            }
        });
        with(|v| v.new_label = label);
        if let Some(e) = with(|v| v.token_error.clone()) {
            ui.label(RichText::new(e).color(p.error));
        }
        if let Some(token) = with(|v| v.created.clone()) {
            ui.add_space(6.0);
            ui.label(
                RichText::new("作ったトークン（この画面を離れると二度と見られません）")
                    .strong()
                    .color(p.strong),
            );
            let export = format!("export {TOKEN_ENV}={token}");
            prompt_box(
                ui,
                p,
                ctx,
                "ai_import_token",
                &export,
                "📋 コピー（シェルに貼って環境変数にする）",
            );
        }
        ui.add_space(8.0);
        let purpose = with(|v| v.purpose.clone());
        let purpose = if purpose.trim().is_empty() {
            "（ここに調べたいテーマを書く）".to_string()
        } else {
            purpose.trim().to_string()
        };
        let origin = crate::dom::origin().unwrap_or_default();
        ui.label(
            RichText::new("Claude Code に渡すプロンプト（調べものは上の欄から入ります）")
                .size(12.5)
                .color(p.strong),
        );
        prompt_box(
            ui,
            p,
            ctx,
            "ai_import_claude",
            &claude_code_prompt(&origin, &purpose, with(|v| v.with_lineage)),
            "📋 Claude Code 用のプロンプトをコピー",
        );
    });
}

fn ensure_tokens(ctx: &egui::Context) {
    let need = with(|v| {
        let need = v.tokens.is_none() && !v.tokens_loading && v.token_error.is_none();
        if need {
            v.tokens_loading = true;
        }
        need
    });
    if !need {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_import_tokens().await;
        with(|v| {
            v.tokens_loading = false;
            match result {
                Ok(t) => v.tokens = Some(t),
                Err(e) => v.token_error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

fn token_list(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
    let Some(tokens) = with(|v| v.tokens.clone()) else {
        ui.spinner();
        return;
    };
    if tokens.is_empty() {
        ui.label(
            RichText::new("連携トークンはまだありません")
                .size(12.5)
                .color(p.weak),
        );
        return;
    }
    for t in tokens {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("🔑 {}", t.label)).color(p.strong));
            let used = t
                .last_used_at
                .map_or("まだ使っていません".to_string(), |at| {
                    format!("最後に使った {}", crate::app::format_time(at))
                });
            ui.label(
                RichText::new(format!(
                    "作成 {}・{used}",
                    crate::app::format_time(t.created_at)
                ))
                .size(11.5)
                .color(p.weak),
            );
            if theme::confirm_delete_button(
                ui,
                ("import_token_delete", t.id),
                "消す",
                "このトークンを消します。このトークンを使っている Claude Code からは取り込めなくなります。",
                true,
            ) {
                delete_token(ctx, t.id);
            }
        });
    }
}

fn create_token(ctx: &egui::Context, label: String) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::create_import_token(&ImportTokenPut { label }).await;
        with(|v| match result {
            Ok(created) => {
                v.created = Some(created.token);
                v.tokens.get_or_insert_with(Vec::new).push(created.info);
                v.token_error = None;
            }
            Err(e) => v.token_error = Some(e),
        });
        ctx.request_repaint();
    });
}

fn delete_token(ctx: &egui::Context, id: i64) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_import_token(id).await;
        with(|v| match result {
            Ok(list) => {
                v.tokens = Some(list);
                v.token_error = None;
            }
            Err(e) => v.token_error = Some(e),
        });
        ctx.request_repaint();
    });
}

/// 画面を離れたら、作ったトークンの表示を消す（もう一度は見せない）。
pub fn forget_created() {
    with(|v| v.created = None);
}
