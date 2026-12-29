//! 「LLM 連携」（#125）: 使える AI の一覧。1 行に 1 つ、いまの状態と、つなぐ操作を出す。右上の「LLM 連携」から開く。
//!
//! - つなぎ方は、選んだ行の下にだけ開く（いつも全部を並べない）
//! - 外の AI に見せる範囲は、一覧の下の 1 文の中で選ぶ

use std::cell::RefCell;

use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke};
use paper_reader_shared::agent::AgentScope;
use paper_reader_shared::agent_run::AiSeen;
use paper_reader_shared::connect::{Client, first_prompt, setup_code};

use crate::app_chrome::LlmLevel;
use crate::state::SharedRef;
use crate::theme::{self, Palette};
use crate::webmcp::Status;

const FLAG_URL: &str = "chrome://flags/#enable-webmcp-testing";
/// 名前の列の幅
const NAME_WIDTH: f32 = 190.0;
/// これより狭ければ、縦に積む
const NARROW: f32 = 520.0;

/// 一覧の行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Claude,
    Copilot,
    Browser,
}

#[derive(Default)]
struct State {
    /// つなぎ方を開いている行
    open: Option<Row>,
    /// Copilot を使う場所（None なら Yomu の中）
    copilot: Option<Client>,
    seen: Option<Vec<AiSeen>>,
    loading: bool,
    /// ファイルでの取り込みを開いている
    file: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 画面を開いたときに、最後に動いた時刻を読み直す。
pub fn mark_stale() {
    with(|s| s.seen = None);
}

fn load(ctx: &egui::Context) {
    if with(|s| s.seen.is_some() || std::mem::replace(&mut s.loading, true)) {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_ai_seen().await;
        with(|s| {
            s.loading = false;
            s.seen = Some(r.unwrap_or_default());
        });
        ctx.request_repaint();
    });
}

/// 名前に `word` を含む AI が、最後に動いた時刻。
fn last_seen(word: &str) -> Option<i64> {
    with(|s| {
        s.seen
            .iter()
            .flatten()
            .filter(|x| x.ai.to_lowercase().contains(word))
            .map(|x| x.at)
            .max()
    })
}

/// 状態の文と色（色だけに頼らないよう、文でも分かるようにする）。
struct Now {
    text: String,
    color: Color32,
}

fn used(p: &Palette, word: &str) -> Now {
    match last_seen(word) {
        Some(at) => Now {
            text: format!("{} に動きました", crate::app::format_time(at)),
            color: p.ok,
        },
        None => Now {
            text: "まだ使っていません".into(),
            color: p.faint,
        },
    }
}

/// 一覧の 1 行。操作が押されたら true。
fn row(
    ui: &mut egui::Ui,
    p: &Palette,
    name: &str,
    sees: &str,
    now: &Now,
    action: Option<&str>,
) -> bool {
    let mut clicked = false;
    let narrow = ui.available_width() < NARROW;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let text = |ui: &mut egui::Ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(9.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, now.color);
                ui.label(RichText::new(&now.text).size(theme::body()).color(p.text));
            });
            ui.label(RichText::new(sees).size(theme::caption()).color(p.weak));
        };
        let title = RichText::new(name)
            .size(theme::title())
            .strong()
            .color(p.strong);
        if narrow {
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width() - 110.0);
                ui.label(title);
                text(ui);
            });
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(NAME_WIDTH, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_width(NAME_WIDTH);
                    ui.label(title);
                },
            );
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width() - 130.0);
                text(ui);
            });
        }
        if let Some(a) = action {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                clicked =
                    theme::named(theme::subtle_button(ui, a), &format!("{name}: {a}")).clicked();
            });
        }
    });
    ui.add_space(12.0);
    clicked
}

fn rule(ui: &mut egui::Ui, p: &Palette) {
    let y = ui.cursor().top();
    ui.painter()
        .hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.card_stroke));
}

/// 開く・閉じるを切り替えるボタンの文字。
fn toggle_label(row: Row, open: Option<Row>, label: &'static str) -> &'static str {
    if open == Some(row) {
        "閉じる"
    } else {
        label
    }
}

fn say(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(theme::body()).color(p.text)).wrap());
}

/// 写して使う文。右端の「コピー」で写す。
fn copyable(ui: &mut egui::Ui, p: &Palette, name: &str, text: &str) {
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if theme::named(
                    theme::quiet_button(ui, "コピー"),
                    &format!("{name}をコピー"),
                )
                .clicked()
                {
                    ui.ctx().copy_text(text.to_string());
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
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
            });
        });
    ui.add_space(12.0);
}

/// 専用のブラウザーを取り次いで使う AI のつなぎ方。
fn bridge(ui: &mut egui::Ui, p: &Palette, client: Client) {
    say(ui, p, client.setup_step());
    copyable(ui, p, "設定", &setup_code(client));
    say(
        ui,
        p,
        &format!(
            "{} を起動し直して、これを渡します。開いたブラウザーで、1 度だけ Yomu にログインします。",
            client.label()
        ),
    );
    let origin = crate::dom::origin().unwrap_or_default();
    copyable(ui, p, "頼む文", &first_prompt(&origin));
}

fn copilot(ui: &mut egui::Ui, p: &Palette, inside: bool) {
    let mut place = with(|s| s.copilot);
    let mut options = vec![
        (Some(Client::CopilotCli), "Copilot CLI"),
        (Some(Client::VsCode), "VS Code"),
    ];
    if inside {
        options.insert(0, (None, "Yomu の中"));
    } else if place.is_none() {
        place = Some(Client::CopilotCli);
    }
    theme::segmented(ui, &mut place, &options);
    with(|s| s.copilot = place);
    ui.add_space(10.0);
    match place {
        None => crate::copilot_view::register(ui, p),
        Some(c) => bridge(ui, p, c),
    }
}

/// 外の AI に見せる範囲と、一時停止。
fn boundary(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let Some(s) = crate::webmcp::settings() else {
        return;
    };
    if !s.policy.enabled {
        say(ui, p, "外の AI は、管理者が使えないようにしています。");
        return;
    }
    let mut prefs = s.prefs;
    let choose = |ui: &mut egui::Ui, scope: &mut AgentScope| {
        egui::ComboBox::from_id_salt("agent_scope")
            .selected_text(scope.label())
            .show_ui(ui, |ui| {
                for v in AgentScope::ALL {
                    if v <= s.policy.max_scope {
                        ui.selectable_value(scope, v, v.label())
                            .on_hover_text(v.hint());
                    }
                }
            });
    };
    let pause = |ui: &mut egui::Ui, paused: &mut bool| {
        let label = if *paused {
            "再開する"
        } else {
            "いったん止める"
        };
        if theme::quiet_button(ui, label)
            .on_hover_text("止めているあいだは、外の AI からの呼び出しをすべて断ります")
            .clicked()
        {
            *paused = !*paused;
        }
    };
    if ui.available_width() < NARROW {
        // 狭い画面では、文の途中に選択を挟むと行がそろわない
        say(
            ui,
            p,
            "任せた Sheaf のうち、外の AI に見せるもの。社外秘の論文は、いつも見せません。",
        );
        ui.horizontal(|ui| {
            choose(ui, &mut prefs.scope);
            pause(ui, &mut prefs.paused);
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            say(ui, p, "外の AI に見せるのは、任せた Sheaf の");
            choose(ui, &mut prefs.scope);
            say(ui, p, "です。社外秘の論文は、いつも見せません。");
            pause(ui, &mut prefs.paused);
        });
    }
    if prefs.paused {
        ui.label(
            RichText::new("いまは止めています")
                .size(theme::body())
                .color(p.warn),
        );
    }
    if prefs != s.prefs {
        crate::webmcp::save_prefs(this, ui.ctx(), prefs);
    }
}

/// このタブで外の AI に渡したもの。
fn handed_over(ui: &mut egui::Ui, p: &Palette) {
    let calls = crate::webmcp::calls();
    if calls.is_empty() {
        return;
    }
    ui.add_space(28.0);
    say(ui, p, "この画面を開いてから渡したもの");
    ui.add_space(4.0);
    egui::Grid::new("connect_calls")
        .num_columns(3)
        .spacing([18.0, 7.0])
        .show(ui, |ui| {
            for c in calls {
                let (text, color) = if c.running {
                    ("動いています".to_string(), p.weak)
                } else if let Some(n) = c.needs {
                    (
                        format!("断りました（「{}」なら使えます）", n.label()),
                        p.warn,
                    )
                } else if c.error.is_empty() {
                    (c.passed.clone(), p.text)
                } else {
                    (c.error.clone(), p.error)
                };
                let cell = |ui: &mut egui::Ui, t: &str, color| {
                    ui.label(RichText::new(t).size(theme::caption()).color(color));
                };
                cell(ui, &crate::app::format_time(c.at), p.weak);
                cell(ui, &c.ai, p.text);
                cell(ui, &text, color);
                ui.end_row();
            }
        });
}

pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    load(&ctx);
    let mut open = with(|s| s.open);
    let flip = |row: Row, open: &mut Option<Row>| {
        *open = if *open == Some(row) { None } else { Some(row) };
    };

    let (level, _, detail) = crate::app::llm_summary(&this.borrow().health);
    let now = match level {
        LlmLevel::Ok => Now {
            text: "使えます".into(),
            color: p.ok,
        },
        LlmLevel::Checking => Now {
            text: "確かめています…".into(),
            color: p.faint,
        },
        LlmLevel::Error => Now {
            text: detail.clone(),
            color: p.error,
        },
    };
    let model = detail.trim_start_matches("モデル: ").to_string();
    let sees = if level == LlmLevel::Ok {
        format!("{model}・文書は外に出ません")
    } else {
        "文書は外に出ません".to_string()
    };
    let again = (level == LlmLevel::Error).then_some("確かめ直す");
    if row(ui, p, "この Mac の LLM", &sees, &now, again) {
        crate::state::refresh_health(this, &ctx);
    }

    rule(ui, p);
    let how = if last_seen("claude").is_some() {
        "つなぎ方"
    } else {
        "つなぐ"
    };
    let how = toggle_label(Row::Claude, open, how);
    let sees = "専用のブラウザーで Yomu を開き、任せた Sheaf を調べます";
    if row(ui, p, "Claude Code", sees, &used(p, "claude"), Some(how)) {
        flip(Row::Claude, &mut open);
    }
    if open == Some(Row::Claude) {
        bridge(ui, p, Client::ClaudeCode);
    }

    rule(ui, p);
    let account = crate::copilot_view::account(&ctx);
    let now = if account.registered && last_seen("copilot").is_none() {
        Now {
            text: "登録してあります".into(),
            color: p.ok,
        }
    } else {
        used(p, "copilot")
    };
    let how = toggle_label(
        Row::Copilot,
        open,
        if account.registered {
            "設定"
        } else {
            "つなぐ"
        },
    );
    let sees = if account.available {
        "Yomu の中・Copilot CLI・VS Code から、任せた Sheaf を調べます"
    } else {
        "Copilot CLI・VS Code から、任せた Sheaf を調べます"
    };
    if row(ui, p, "GitHub Copilot", sees, &now, Some(how)) {
        flip(Row::Copilot, &mut open);
    }
    if open == Some(Row::Copilot) {
        copilot(ui, p, account.available);
    }

    rule(ui, p);
    let (now, how) = match crate::webmcp::status() {
        Status::Installed(_) => (
            Now {
                text: "使えます".into(),
                color: p.ok,
            },
            None,
        ),
        Status::Installing | Status::Unknown => (
            Now {
                text: "確かめています…".into(),
                color: p.faint,
            },
            None,
        ),
        Status::Unsupported => (
            Now {
                text: "WebMCP が有効になっていません".into(),
                color: p.faint,
            },
            Some(toggle_label(Row::Browser, open, "有効にする")),
        ),
        Status::Disabled => (
            Now {
                text: "管理者が使えないようにしています".into(),
                color: p.faint,
            },
            None,
        ),
        Status::Failed(e) => (
            Now {
                text: e,
                color: p.error,
            },
            None,
        ),
    };
    let sees = "Chrome・Edge に付いている AI が、開いている Yomu を使います";
    if row(ui, p, "このブラウザーの AI", sees, &now, how) {
        flip(Row::Browser, &mut open);
    }
    if open == Some(Row::Browser) {
        say(
            ui,
            p,
            "このアドレスを開いて Enabled にし、ブラウザーを再起動します（Edge は edge://flags で同じ項目を探します）。",
        );
        copyable(ui, p, "アドレス", FLAG_URL);
    }
    rule(ui, p);
    with(|s| s.open = open);

    ui.add_space(24.0);
    boundary(this, ui, p);
    handed_over(ui, p);

    ui.add_space(28.0);
    let mut file = with(|s| s.file);
    let label = if file {
        "ファイルでの取り込みを閉じる"
    } else {
        "ほかの AI が調べた結果を、ファイルで取り込む"
    };
    if theme::quiet_button(ui, label).clicked() {
        file = !file;
    }
    with(|s| s.file = file);
    if file {
        ui.add_space(8.0);
        crate::ai_import_view::page(this, ui, p);
    }
}
