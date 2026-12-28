//! 論文ライブラリの「✨ AI から取り込む」（#97）。生成 AI が調べた論文を、経緯（AI と調べもの）の消えない印つきで取り込む。
//!
//! - ファイルから: AI の名前と調べものを入れると、形を守らせるプロンプトを出す（コピーして生成 AI に渡す）。
//!   返ってきた JSON（か、`manifest.json` と PDF の ZIP）を選ぶと取り込み、論文ごとの結果を出す
//! - 系統図（#109）: レ点で、プロンプトに系統図の XML の書き方を足す。対象は調べた論文か、論文グラフのツリーの論文も入れるか。
//!   書き方とひな形もここに出す（論文グラフの系統図の画面からここへ移した）
//! - ブラウザーの AI エージェントと連携（WebMCP。#111）: このタブにツールを登録し、エージェントがログインのまま取り込む。
//!   トークンは使わない（Claude Code の連携トークンはやめた）

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::ai_import::{
    ImportResult, LineageAsk, MAX_AI_NAME_CHARS, MAX_PURPOSE_CHARS, import_prompt,
};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::theme::{self, Palette};

struct View {
    ai: String,
    purpose: String,
    busy: bool,
    result: Option<Result<ImportResult, String>>,
    /// 系統図（XML）も作らせる（プロンプトに書き方を足す。既定はオン）
    with_lineage: bool,
    /// 系統図に、論文グラフのツリーの論文も入れる（ツリーの番号。None なら調べた論文だけ）
    lineage_tree: Option<i64>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            ai: "ChatGPT".into(),
            purpose: String::new(),
            busy: false,
            result: None,
            with_lineage: true,
            lineage_tree: None,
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
pub fn page(this: &crate::state::SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    let ask = lineage_section(this, ui, p);
    ui.add_space(8.0);
    file_section(ui, p, &ctx, &ask);
    ui.add_space(12.0);
    webmcp_section(this, ui, p, &ctx);
}

/// 系統図も作らせるか（#109）。レ点と、対象（調べた論文だけか、論文グラフのツリーの論文も入れるか）、書き方。
fn lineage_section(this: &crate::state::SharedRef, ui: &mut egui::Ui, p: &Palette) -> LineageAsk {
    let ctx = ui.ctx().clone();
    let (mut on, mut tree) = with(|v| (v.with_lineage, v.lineage_tree));
    let trees: Vec<(i64, String, u32)> = this
        .borrow()
        .library
        .trees
        .iter()
        .filter(|t| t.count > 0)
        .map(|t| (t.id, t.name.clone(), t.count))
        .collect();
    let mut ask = LineageAsk::Off;
    theme::card(ui, |ui| {
        ui.checkbox(&mut on, "\u{E67C} 系統図（XML）も作らせる")
            .on_hover_text(
                "下のプロンプトに系統図の XML の書き方を足し、論文の系譜を作らせます。取り込むと「Sheaf」の「論文グラフと系統図」に入ります。外すと論文だけを調べさせます",
            );
        if !on {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("系統図にする論文:")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            let label = tree
                .and_then(|id| trees.iter().find(|t| t.0 == id))
                .map_or_else(
                    || "調べた論文だけ".to_string(),
                    |t| format!("調べた論文 ＋ ツリー「{}」（{} 本）", t.1, t.2),
                );
            egui::ComboBox::from_id_salt("ai_import_lineage_tree")
                .selected_text(label)
                .width(320.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut tree, None, "調べた論文だけ");
                    for (id, name, count) in &trees {
                        ui.selectable_value(
                            &mut tree,
                            Some(*id),
                            format!("調べた論文 ＋ ツリー「{name}」（{count} 本）"),
                        );
                    }
                });
        });
        if trees.is_empty() {
            ui.label(
                RichText::new(
                    "論文グラフのツリーに論文を入れると、そのツリーの論文も系統図の対象にできます",
                )
                .size(crate::theme::caption())
                .color(p.weak),
            );
        }
        egui::CollapsingHeader::new(
            RichText::new("系統図の XML の書き方・ひな形")
                .size(crate::theme::caption())
                .color(p.accent),
        )
        .id_salt("ai_import_lineage_spec")
        .show(ui, |ui| {
            ui.label(
                RichText::new(paper_reader_shared::lineage::SPEC)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if theme::subtle_button(ui, "\u{E198} ひな形をコピー").clicked() {
                ctx.copy_text(paper_reader_shared::lineage::TEMPLATE_XML.to_string());
            }
        });
        ask = match tree.and_then(|id| {
            let s = this.borrow();
            let name = s.library.trees.iter().find(|t| t.id == id)?.name.clone();
            // 論文の一覧は、いま論文グラフで開いているツリーのものだけ手元にある
            (s.library.tree_id == id && !s.library.loading).then(|| {
                let papers = s
                    .library
                    .nodes
                    .iter()
                    .map(|n| (n.paper_id.clone(), n.title.clone()))
                    .collect::<Vec<_>>();
                (name, papers)
            })
        }) {
            Some((tree, papers)) => LineageAsk::Papers { tree, papers },
            None => LineageAsk::Researched,
        };
        if tree.is_some() && ask == LineageAsk::Researched {
            ui.label(
                RichText::new(
                    "このツリーの論文を読み込み中…（論文グラフで開いているツリーに切り替えます）",
                )
                .size(crate::theme::caption())
                .color(p.weak),
            );
            if let Some(id) = tree {
                crate::tree_bar::select(this, &ctx, id);
            }
        }
    });
    with(|v| {
        v.with_lineage = on;
        v.lineage_tree = tree;
    });
    ask
}

// ───────────── ファイルから ─────────────

fn file_section(ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, ask: &LineageAsk) {
    theme::card(ui, |ui| {
        theme::section_title(ui, "\u{E23A} 生成 AI の結果（JSON・ZIP）を取り込む");
        ui.label(
            RichText::new(
                "1. AI の名前と調べものを入れる　2. 出てきたプロンプトをコピーして生成 AI に渡す　3. 返ってきた JSON（PDF を添えるなら manifest.json と PDF の ZIP）を選ぶ",
            )
            .size(crate::theme::caption())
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
                    crate::text_field::TextField::singleline(&mut ai)
                        .hint_text("ChatGPT・Gemini など")
                        .char_limit(MAX_AI_NAME_CHARS)
                        .desired_width(240.0),
                );
                ui.end_row();
                ui.label("調べもの");
                theme::add_text_edit(
                    ui,
                    crate::text_field::TextField::singleline(&mut purpose)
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
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        } else {
            let prompt = import_prompt(ai.trim(), purpose.trim(), ask);
            prompt_box(
                ui,
                p,
                ctx,
                "ai_import_prompt",
                &prompt,
                "\u{E198} プロンプトをコピー",
            );
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let busy = with(|v| v.busy);
            if theme::primary_button(ui, "\u{E256} JSON・ZIP を選んで取り込む", !busy)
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
                    ui.label(
                        RichText::new(text)
                            .monospace()
                            .size(crate::theme::caption())
                            .color(p.text),
                    );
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
                    "{} 件を取り込みました（{} 件中）。マイライブラリ・PDF で、\u{E6A2} の印つきで見られます",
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
                    ui.label(
                        RichText::new(&item.title)
                            .size(crate::theme::caption())
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(&item.message)
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                });
            }
            if let Some(l) = &r.lineage {
                ui.add_space(4.0);
                if l.ok {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("\u{E67C} 系統図「{}」を作りました", l.title))
                                .color(p.ok),
                        );
                        if let Some(id) = l.id
                            && theme::subtle_button(ui, "\u{E67C} 系統図を見る").clicked()
                        {
                            crate::lineage_view::open_chart(ui.ctx(), id);
                            OPEN_GRAPH.with(|c| c.set(true));
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(format!(
                            "\u{E67C} 系統図は取り込めませんでした: {}",
                            l.message
                        ))
                        .size(crate::theme::caption())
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
                        crate::webmcp::refresh_views(&ctx);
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

// ───────────── ブラウザーの AI エージェントと連携（WebMCP。#111） ─────────────

fn webmcp_section(
    this: &crate::state::SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    ctx: &egui::Context,
) {
    use crate::webmcp::Status;
    theme::card(ui, |ui| {
        theme::section_title(
            ui,
            "\u{E288} ブラウザーの AI エージェントと連携する（WebMCP）",
        );
        ui.label(
            RichText::new(
                "WebMCP に対応したブラウザーでこの画面を開いていると、ブラウザーの AI エージェントが下のツールで調べ、Sheaf に下書きを書けます。\
                 動いているあいだは画面の隅に進み具合が出て、⤢ で詳しく見られます。下書きは、あなたが反映するまで本物のデータになりません。\
                 頼むときは、Sheaf の「AI に任せる」をオンにして、そこの頼む文を使うのがいちばん簡単です",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
        let (text, color) = match crate::webmcp::status() {
            Status::Installed(n) => (format!("✔ このタブに {n} 個のツールを登録しています"), p.ok),
            Status::Installing => ("ツールを登録しています…".to_string(), p.weak),
            Status::Unsupported => (
                "このブラウザーは WebMCP に対応していません（対応したブラウザーで開くと使えます）"
                    .to_string(),
                p.weak,
            ),
            Status::Disabled => (
                "管理者が、このサーバーでは使えないようにしています".to_string(),
                p.weak,
            ),
            Status::Failed(e) => (format!("ツールを登録できませんでした: {e}"), p.error),
            Status::Unknown => ("確かめています…".to_string(), p.weak),
        };
        if matches!(crate::webmcp::status(), Status::Unsupported) {
            crate::theme::notice(ui, &text);
        } else {
            ui.label(
                RichText::new(text)
                    .size(crate::theme::caption())
                    .color(color),
            );
        }
        if theme::secondary_button(ui, "動きの見本を見る")
            .on_hover_text("何も送信・保存しません")
            .clicked()
        {
            crate::webmcp::demo(this, ctx);
        }
        ui.add_space(4.0);
        for t in paper_reader_shared::agent::AGENT_TOOLS {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(t.name)
                        .monospace()
                        .size(crate::theme::caption())
                        .color(p.text),
                );
                ui.label(
                    RichText::new(t.description)
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                if t.needs > paper_reader_shared::agent::AgentScope::Titles {
                    theme::chip(ui, t.needs.label(), p.accent, p.accent_soft)
                        .on_hover_text("この範囲を渡してよいと決めたときだけ使えます");
                }
            });
        }
        ui.add_space(8.0);
        let purpose = with(|v| v.purpose.clone());
        let purpose = if purpose.trim().is_empty() {
            "（ここに調べたいテーマを書く）".to_string()
        } else {
            purpose.trim().to_string()
        };
        ui.label(
            RichText::new("AI エージェントに渡すプロンプト（調べものは上の欄から入ります）")
                .size(crate::theme::caption())
                .color(p.strong),
        );
        prompt_box(
            ui,
            p,
            ctx,
            "ai_import_webmcp",
            &paper_reader_shared::sheaf_prompt::sheaf_prompt(
                paper_reader_shared::sheaf_prompt::SheafTask::Research,
                None,
                &purpose,
            ),
            "\u{E198} AI エージェント用のプロンプトをコピー",
        );
    });
}
