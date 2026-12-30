//! 自分のライブラリ全体への質問（論文ライブラリの「質問する」）と、答えの見せ方。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::passage::{AskScope, AskSource, MAX_QUESTION_CHARS};

use crate::assist_stream::{Phase, Stream};
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    question: String,
    tag: String,
    stream: Stream,
    scope: Option<AskScope>,
    loading: bool,
    error: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 次に開いたときに、使える文書を数え直す。
pub fn mark_stale() {
    with(|s| s.scope = None);
}

fn load(ctx: &egui::Context) {
    with(|s| s.loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_ask_scope().await;
        with(|s| {
            s.loading = false;
            match r {
                Ok(r) => s.scope = Some(r),
                Err(e) => {
                    s.error = Some(e);
                    s.scope = Some(AskScope::default());
                }
            }
        });
        ctx.request_repaint();
    });
}

/// 質問の欄。送るなら true。
pub fn question_box(ui: &mut egui::Ui, q: &mut String, enabled: bool) -> bool {
    theme::add_text_edit(
        ui,
        TextField::multiline(q)
            .hint_text("例: 硫化物系の固体電解質で、イオン伝導度がいちばん高いのは？")
            .char_limit(MAX_QUESTION_CHARS)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    theme::primary_button(ui, "\u{E3E8} 聞く", enabled && !q.trim().is_empty()).clicked()
}

/// 答えと、その根拠の一覧。
pub fn answer(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, stream: &Stream, id: &str) {
    if stream.phase() == Phase::Idle {
        return;
    }
    ui.add_space(8.0);
    // 聞いた直後に、答えの頭が見える所まで送る
    let asked = egui::Id::unique((id, "asked"));
    let running = stream.phase().running();
    let was = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(asked), running));
    if running && !was {
        ui.scroll_to_cursor(Some(egui::Align::Center));
    }
    theme::card(ui, |ui| stream.show(ui, p, id));
    let sources: Vec<AskSource> = serde_json::from_str(&stream.sources()).unwrap_or_default();
    if sources.is_empty() {
        return;
    }
    let text = stream.text();
    ui.add_space(6.0);
    ui.label(
        RichText::new("根拠（押すと本文のその場所へ移ります）")
            .size(theme::caption())
            .color(p.weak),
    );
    for s in &sources {
        // 答えの中で使われた番号を目立たせる
        let used = text.contains(&format!("[{}]", s.n));
        let color = if used { p.text } else { p.weak };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("[{}]", s.n)).strong().color(color));
            crate::paper_tools::loc_button(this, ui, p, &s.key, s.loc, &s.quote);
            ui.label(RichText::new(&s.title).size(theme::caption()).color(color));
        });
        let quote = paper_reader_shared::note::plain_tex(&s.quote);
        ui.label(RichText::new(quote).size(theme::caption()).color(p.weak));
    }
}

/// 論文ライブラリの「質問する」。
pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    if with(|s| s.scope.is_none() && !s.loading) {
        load(ui.ctx());
    }
    let (mut q, mut tag, stream, scope, error) = with(|s| {
        (
            s.question.clone(),
            s.tag.clone(),
            s.stream.clone(),
            s.scope.clone(),
            s.error.clone(),
        )
    });
    if let Some(e) = error {
        ui.label(RichText::new(e).color(p.error));
    }
    let n = scope.as_ref().map_or(0, |s| s.docs.len());
    ui.label(
        RichText::new(match &scope {
            None => "読み込み中…".to_string(),
            Some(_) if n == 0 => {
                "まだ質問に使える文書がありません。論文や PDF を開き、右の「この論文」→「質問」で「この論文を質問に使う」を押してください。マイライブラリに入れた論文は、開いてしばらくすると自動で使えるようになります".to_string()
            }
            Some(_) => format!("{n} 件の文書から根拠を探して答えます。文書も質問も、このサーバーの外には送りません"),
        })
        .size(theme::caption())
        .color(p.weak),
    );
    let tags = crate::mylib_view::tag_names(ui.ctx());
    if !tags.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("聞く範囲")
                    .size(theme::caption())
                    .color(p.weak),
            );
            egui::ComboBox::from_id_salt("ask_tag")
                .selected_text(if tag.is_empty() { "すべて" } else { &tag })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut tag, String::new(), "すべて");
                    for t in &tags {
                        ui.selectable_value(&mut tag, t.clone(), t);
                    }
                });
        });
    }
    let send = question_box(ui, &mut q, n > 0 && !stream.phase().running());
    with(|s| {
        s.question = q.clone();
        s.tag = tag.clone();
    });
    if send {
        stream.start(
            ui.ctx(),
            "/api/ask",
            serde_json::json!({ "question": q, "tag": tag }),
        );
    }
    answer(this, ui, p, &stream, "ask_library");
}
