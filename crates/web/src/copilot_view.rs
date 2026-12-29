//! GitHub Copilot に任せる（#127）: 本人のトークンの登録（「LLM 連携」）と、送る前の承認。
//!
//! - 任せるたびに、何がどこへ送られるかを見せて承認をもらう。承認が無ければサーバーも動かさない
//! - サーバーに COPILOT_BIN が無ければ、何も出さない

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::agent::AgentScope;
use paper_reader_shared::agent_run::{CopilotAccount, Engine, RunStart};
use paper_reader_shared::sheaf::{SheafDetail, SheafInfo};
use paper_reader_shared::sheaf_prompt::SheafTask;

use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    account: Option<CopilotAccount>,
    loading: bool,
    token: String,
    error: Option<String>,
    /// 承認を求めている Sheaf
    ask: Option<Ask>,
}

#[derive(Clone)]
struct Ask {
    sheaf: i64,
    name: String,
    papers: usize,
    secret: usize,
    task: SheafTask,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn run(
    ctx: &egui::Context,
    request: impl std::future::Future<Output = Result<CopilotAccount, String>> + 'static,
) {
    with(|s| {
        s.loading = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = request.await;
        with(|s| {
            s.loading = false;
            match r {
                Ok(a) => {
                    s.account = Some(a);
                    s.token.clear();
                }
                Err(e) => {
                    s.account.get_or_insert_default();
                    s.error = Some(e);
                }
            }
        });
        ctx.request_repaint();
    });
}

fn account(ctx: &egui::Context) -> CopilotAccount {
    if with(|s| s.account.is_none() && !s.loading) {
        run(ctx, crate::api::fetch_copilot());
    }
    with(|s| s.account.unwrap_or_default())
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}

/// 「LLM 連携」の、自分の Copilot の登録。
pub fn section(ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    let a = account(&ctx);
    if !a.available {
        return;
    }
    ui.add_space(20.0);
    theme::section_title(ui, "Yomu の中で GitHub Copilot を使う");
    if a.registered {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("登録してあります。Sheaf の「AI に頼む」から使えます").color(p.text),
            );
            if theme::confirm_button(
                ui,
                "copilot_remove",
                "登録を外す",
                "本当に外す",
                "このサーバーに置いたトークンを消します。",
                true,
            ) {
                run(&ctx, async {
                    crate::api::delete_copilot().await?;
                    crate::api::fetch_copilot().await
                });
            }
        });
    } else {
        caption(
            ui,
            p,
            "GitHub の設定 → Developer settings → Fine-grained tokens で、「Copilot Requests」を許可したトークンを作って入れます。暗号化して保存し、画面には出しません",
        );
        let (mut token, loading) = with(|s| (s.token.clone(), s.loading));
        ui.horizontal_wrapped(|ui| {
            theme::add_text_edit(
                ui,
                TextField::singleline(&mut token)
                    .id_salt("copilot_token")
                    .password(true)
                    .hint_text("github_pat_…")
                    .desired_width(300.0),
            );
            let ready = !loading && !token.trim().is_empty();
            if theme::primary_button(ui, "登録", ready).clicked() {
                let t = token.trim().to_string();
                run(&ctx, async move { crate::api::put_copilot(t).await });
            }
        });
        with(|s| {
            if !s.token.is_empty() || !token.is_empty() {
                s.token = token;
            }
        });
    }
    if let Some(e) = with(|s| s.error.clone()) {
        ui.label(RichText::new(e).size(theme::caption()).color(p.error));
    }
}

/// Sheaf の「AI に頼む」に出すボタン（登録していなければ出さない）。
pub fn button(ui: &mut egui::Ui, info: &SheafInfo, d: &SheafDetail, ready: bool) {
    if !account(ui.ctx()).registered {
        return;
    }
    if ui
        .add_enabled_ui(ready, |ui| theme::secondary_button(ui, "Copilot に任せる…"))
        .inner
        .on_hover_text("新しい論文も arXiv から探します。送る前に、送る内容を確かめます")
        .clicked()
    {
        let ask = Ask {
            sheaf: info.id,
            name: info.name.clone(),
            papers: info.papers.len().saturating_sub(d.secret.len()),
            secret: d.secret.len(),
            task: SheafTask::Research,
        };
        with(|s| s.ask = Some(ask));
    }
}

fn line(ui: &mut egui::Ui, p: &Palette, head: &str, text: &str) {
    ui.add_space(8.0);
    caption(ui, p, head);
    ui.add(egui::Label::new(RichText::new(text).size(theme::body()).color(p.text)).wrap());
}

/// 送る前の承認。毎フレーム呼ぶ（求めていなければ何もしない）。
pub fn show(ctx: &egui::Context, p: &Palette) {
    let Some(mut ask) = with(|s| s.ask.clone()) else {
        return;
    };
    let scope = crate::webmcp::settings().map_or(AgentScope::Titles, |s| s.scope());
    let mut close = false;
    let r = egui::Modal::new(egui::Id::unique("copilot_consent")).show(ctx, |ui| {
        ui.set_width(460.0_f32.min(ctx.content_rect().width() - 48.0));
        ui.label(
            RichText::new("GitHub Copilot に送る内容")
                .size(theme::title())
                .strong()
                .color(p.strong),
        );
        theme::notice(
            ui,
            "この Sheaf の内容が、社外の GitHub に送られます。会社の決まりで認められているかを確かめてください",
        );
        let mut sent = format!(
            "Sheaf「{}」の名前と知りたいこと、論文 {} 本の題名・著者・タグ",
            ask.name, ask.papers
        );
        if scope >= AgentScope::Summaries {
            sent.push_str("、結論・比較表・要点・質問の答え");
        }
        if scope >= AgentScope::Excerpts {
            sent.push_str("、本文の抜粋");
        }
        line(ui, p, "送るもの", &sent);
        let kept = if ask.secret > 0 {
            format!(
                "社外秘・極秘の論文 {} 本（題名も、あることも伝えません。結論と未解決の点も送りません）",
                ask.secret
            )
        } else {
            "社外秘・極秘にした論文（この Sheaf にはありません）".to_string()
        };
        line(ui, p, "送らないもの", &kept);
        line(
            ui,
            p,
            "Copilot ができること",
            "arXiv で論文を探し、下書きに書くこと。反映するかは、あなたが決めます。あなたの Copilot の利用枠を使います",
        );
        ui.add_space(12.0);
        let options: Vec<(SheafTask, &str)> =
            [SheafTask::Research, SheafTask::Update, SheafTask::Table]
                .into_iter()
                .map(|t| (t, t.label()))
                .collect();
        theme::segmented(ui, &mut ask.task, &options);
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(ui, "承認して送る", true).clicked() {
                let req = RunStart {
                    engine: Engine::Copilot,
                    task: ask.task,
                    consent: true,
                };
                crate::agent_runs::start(ctx, ask.sheaf, req);
                close = true;
            }
            if theme::subtle_button(ui, "やめる").clicked() {
                close = true;
            }
        });
    });
    close |= r.should_close();
    with(|s| s.ask = (!close).then_some(ask));
}
