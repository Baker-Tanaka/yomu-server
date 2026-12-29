//! 「LLM 連携」（#125）: この Mac の LLM と、ブラウザーの AI エージェント（WebMCP）がつながっているか、つなぎ方。
//! 右上の「LLM 連携」から開く。

use std::cell::Cell;

use eframe::egui::{self, Color32, RichText};
use paper_reader_shared::agent::AgentScope;
use paper_reader_shared::connect::{Client, first_prompt, setup_code};

use crate::app_chrome::LlmLevel;
use crate::state::SharedRef;
use crate::theme::{self, Palette};
use crate::webmcp::Status;

const FLAG_URL: &str = "chrome://flags/#enable-webmcp-testing";

thread_local! {
    static CLIENT: Cell<Client> = const { Cell::new(Client::ClaudeCode) };
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}

/// 状態の 1 行（丸・名前・状態）。
fn state_row(ui: &mut egui::Ui, p: &Palette, name: &str, color: Color32, text: &str) {
    ui.horizontal_wrapped(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.5, color);
        ui.label(
            RichText::new(name)
                .size(theme::body())
                .strong()
                .color(p.strong),
        );
        ui.label(RichText::new(text).size(theme::body()).color(p.text));
    });
}

/// コピーできる 1 かたまり（コマンド・設定・頼む文）。
fn code(ui: &mut egui::Ui, p: &Palette, text: &str, button: &str) {
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .monospace()
                        .size(theme::caption())
                        .color(p.text),
                )
                .wrap(),
            );
        });
    if theme::secondary_button(ui, button).clicked() {
        ui.ctx().copy_text(text.to_string());
    }
}

/// 外の AI に渡してよい範囲・一時停止と、このタブで渡したものの記録。
fn handed_over(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let Some(s) = crate::webmcp::settings().filter(|s| s.policy.enabled) else {
        return;
    };
    let ctx = ui.ctx().clone();
    ui.add_space(20.0);
    theme::section_title(ui, "外の AI に渡してよい範囲");
    let mut prefs = s.prefs;
    let options: Vec<(AgentScope, &str)> = AgentScope::ALL
        .into_iter()
        .filter(|v| *v <= s.policy.max_scope)
        .map(|v| (v, v.label()))
        .collect();
    theme::segmented(ui, &mut prefs.scope, &options);
    caption(
        ui,
        p,
        &format!(
            "{}。社外秘・極秘のものは、どの範囲でも渡しません",
            prefs.scope.hint()
        ),
    );
    theme::switch_row(
        ui,
        &mut prefs.paused,
        "一時停止",
        Some("外の AI からの呼び出しを、すべて断ります"),
    );
    if prefs != s.prefs {
        crate::webmcp::save_prefs(this, &ctx, prefs);
    }
    let calls = crate::webmcp::calls();
    if calls.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(
        RichText::new(format!("このタブで外の AI に渡したもの {}", calls.len())).color(p.accent),
    )
    .id_salt("connect_calls")
    .show(ui, |ui| {
        for c in calls {
            let (text, color) = if c.running {
                ("動いています".to_string(), p.weak)
            } else if let Some(n) = c.needs {
                (format!("範囲を「{}」にすると使えます", n.label()), p.warn)
            } else if c.error.is_empty() {
                (c.passed.clone(), p.text)
            } else {
                (c.error.clone(), p.error)
            };
            ui.horizontal_wrapped(|ui| {
                caption(ui, p, &crate::app::format_time(c.at));
                caption(ui, p, &format!("{} / {}", c.ai, c.label));
                ui.label(RichText::new(text).size(theme::caption()).color(color));
            });
        }
    });
}

pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    let (level, _, detail) = crate::app::llm_summary(&this.borrow().health);
    let (color, text) = match level {
        LlmLevel::Ok => (p.ok, format!("使えます（{detail}）")),
        LlmLevel::Checking => (p.weak, detail),
        LlmLevel::Error => (p.error, detail),
    };
    state_row(ui, p, "この Mac の LLM", color, &text);
    let status = crate::webmcp::status();
    let (color, text) = match &status {
        Status::Installed(n) => (p.ok, format!("使えます（{n} 個のツールを見せています）")),
        Status::Installing | Status::Unknown => (p.weak, "確かめています…".to_string()),
        Status::Unsupported => (p.warn, "このブラウザーでは有効になっていません".to_string()),
        Status::Disabled => (p.warn, "管理者が使えないようにしています".to_string()),
        Status::Failed(e) => (p.error, format!("ツールを用意できませんでした: {e}")),
    };
    state_row(ui, p, "WebMCP", color, &text);
    ui.horizontal_wrapped(|ui| {
        if theme::subtle_button(ui, "確かめ直す").clicked() {
            crate::state::refresh_health(this, &ctx);
        }
    });

    handed_over(this, ui, p);

    ui.add_space(20.0);
    theme::section_title(ui, "Claude Code・GitHub Copilot とつなぐ");
    caption(
        ui,
        p,
        "AI が専用のブラウザーを開き、その中の Yomu で論文を調べて Sheaf に下書きを書きます。反映するかは、あなたが決めます",
    );
    ui.add_space(6.0);
    let mut client = CLIENT.get();
    let options: Vec<(Client, &str)> = Client::ALL.iter().map(|c| (*c, c.label())).collect();
    theme::segmented(ui, &mut client, &options);
    CLIENT.set(client);
    let step = |ui: &mut egui::Ui, n: u8, text: &str| {
        ui.add_space(10.0);
        ui.label(
            RichText::new(format!("{n}. {text}"))
                .size(theme::body())
                .color(p.text),
        );
    };
    step(ui, 1, client.setup_step());
    code(ui, p, &setup_code(client), "設定をコピー");
    step(
        ui,
        2,
        &format!(
            "{} を起動し直して、次の文を渡します。専用のブラウザーが開いたら、Yomu にログインします（最初の 1 回だけ）",
            client.label()
        ),
    );
    let origin = crate::dom::origin().unwrap_or_default();
    code(ui, p, &first_prompt(&origin), "頼む文をコピー");
    step(
        ui,
        3,
        "調べてほしい Sheaf の「外の AI にも任せる」をオンにして、そこの頼む文を渡します",
    );

    crate::copilot_view::section(ui, p);

    ui.add_space(20.0);
    theme::section_title(ui, "いつものブラウザーで WebMCP を使う");
    caption(
        ui,
        p,
        "ブラウザーに付いている AI エージェントから使うときだけ要ります。Chrome は、次のアドレスを開いて Enabled にし、再起動します（Edge は edge://flags から同じ項目を探します）",
    );
    code(ui, p, FLAG_URL, "アドレスをコピー");

    ui.add_space(20.0);
    egui::CollapsingHeader::new(
        RichText::new("WebMCP を使えない AI の調べた結果を、ファイルで取り込む").color(p.accent),
    )
    .id_salt("connect_file")
    .show(ui, |ui| crate::ai_import_view::page(this, ui, p));
}
