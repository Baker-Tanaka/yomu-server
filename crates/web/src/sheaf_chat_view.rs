//! Sheaf の「質問」（#126）: その Sheaf の論文だけを根拠に答える会話。会話は本人用に残る。
//!
//! - 本文をまだ取り込んでいない論文は、この画面を開いているあいだに裏で 1 本ずつ取り込む（HTML の全文があるもの）。
//!   PDF は、開いたときに取り込む
//! - 良い答えは「結論に使う」で、まとめの編集に移せる（保存するまで変わらない）

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::passage::{MAX_QUESTION_CHARS, PassagesPut};
use paper_reader_shared::sheaf::{SheafDetail, SheafInfo};
use paper_reader_shared::sheaf_chat::{
    ChatDoc, ChatTurn, DocState, Readiness, SheafAsk, SheafChat,
};

use crate::assist_stream::{Phase, Stream};
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

/// 取り込みの続き具合を読み直す間隔（ミリ秒）
const POLL_MS: i32 = 3_000;

#[derive(Default)]
struct State {
    /// 開いている Sheaf
    id: i64,
    data: Option<SheafChat>,
    loading: bool,
    error: Option<String>,
    input: String,
    /// 答えている途中の質問
    asking: Option<(String, Stream)>,
    /// いま本文を取り込んでいる論文の題名
    reading: Option<String>,
    /// 取り込めなかった論文（この画面では、もう試さない）
    failed: Vec<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}

/// 開いた Sheaf が変わったら、前の会話を閉じる。
fn sync(ctx: &egui::Context, id: i64) {
    let changed = with(|s| {
        if s.id == id {
            return false;
        }
        if let Some((_, stream)) = &s.asking {
            stream.clear();
        }
        *s = State {
            id,
            ..Default::default()
        };
        true
    });
    if changed || with(|s| s.data.is_none() && !s.loading && s.error.is_none()) {
        load(ctx, id);
    }
}

fn load(ctx: &egui::Context, id: i64) {
    with(|s| s.loading = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_sheaf_chat(id).await;
        with(|s| {
            if s.id != id {
                return;
            }
            s.loading = false;
            match r {
                Ok(d) => {
                    // 答え終わった質問は、残した会話のほうで出す
                    let kept = |q: &str| d.turns.last().is_some_and(|t| t.question == q);
                    let done = s
                        .asking
                        .as_ref()
                        .is_some_and(|(q, a)| a.phase() == Phase::Done && kept(q));
                    if done {
                        s.asking = None;
                    }
                    s.data = Some(d);
                    s.error = None;
                }
                Err(e) => s.error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

/// 論文が増えた・減ったときに読み直す。
pub fn mark_stale() {
    with(|s| {
        s.data = None;
        s.error = None;
    });
}

/// 本文を取り込んでいない論文を 1 本取り込む（終わったら、次の描画でその次へ進む）。
fn read_next(ctx: &egui::Context, id: i64, docs: &[ChatDoc]) {
    let next = with(|s| docs.iter().find(|d| d.fetchable(&s.failed)).cloned());
    let Some(doc) = next else { return };
    with(|s| s.reading = Some(doc.title.clone()));
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = read_body(&doc.key, &doc.title).await;
        let current = with(|s| {
            if s.id != id {
                return false;
            }
            s.reading = None;
            match r {
                Ok(()) => {
                    let docs = s.data.iter_mut().flat_map(|d| d.docs.iter_mut());
                    for d in docs.filter(|d| d.key == doc.key) {
                        d.state = DocState::Preparing;
                    }
                }
                Err(_) => s.failed.push(doc.key),
            }
            true
        });
        if current {
            ctx.request_repaint();
        }
    });
}

/// 論文の本文を取ってきて、質問・照合に使えるように取り込む。
pub async fn read_body(key: &str, title: &str) -> Result<(), String> {
    let paper = crate::api::fetch_paper_body(key).await?;
    let passages = crate::dom::passages_of_html(&paper.html).ok_or("本文を読めません")?;
    crate::api::put_passages(&PassagesPut {
        key: key.to_string(),
        title: title.to_string(),
        passages,
    })
    .await?;
    Ok(())
}

/// 探せるようになるまで、ときどき読み直す。
fn poll(ctx: &egui::Context, id: i64) {
    if with(|s| std::mem::replace(&mut s.loading, true)) {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        crate::doc_text::sleep(POLL_MS).await;
        with(|s| s.loading = false);
        if with(|s| s.id == id) {
            load(&ctx, id);
        }
    });
}

/// 取り込みを 1 歩進める（毎フレーム呼ぶ）。
fn advance(ctx: &egui::Context, id: i64, docs: &[ChatDoc]) {
    if with(|s| s.reading.is_none()) {
        read_next(ctx, id, docs);
        if docs.iter().any(|x| x.state == DocState::Preparing) {
            poll(ctx, id);
        }
    }
}

/// AI に任せる前に、Sheaf の論文の本文を取り込む（毎フレーム呼ぶ）。一覧を読み込む前は None。
pub fn prepare(ctx: &egui::Context, id: i64) -> Result<Option<Readiness>, String> {
    sync(ctx, id);
    if let Some(e) = with(|s| s.error.clone()) {
        return Err(e);
    }
    let Some(docs) = with(|s| s.data.as_ref().map(|d| d.docs.clone())) else {
        return Ok(None);
    };
    advance(ctx, id, &docs);
    Ok(Some(with(|s| Readiness::of(&docs, &s.failed))))
}

/// 何本に聞けるかと、取り込みの進み具合。1 本でも聞けるなら true。
fn readiness(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, docs: &[ChatDoc]) -> bool {
    let count = |s: DocState| docs.iter().filter(|d| d.state == s).count();
    let ready = count(DocState::Ready);
    let (reading, failed) = with(|s| (s.reading.clone(), s.failed.clone()));
    let mut text = format!("{} 本のうち {ready} 本に聞けます", docs.len());
    if let Some(t) = &reading {
        text.push_str(&format!("。「{t}」を読んでいます"));
    } else if count(DocState::Preparing) > 0 {
        text.push_str(&format!(
            "。{} 本を探せるようにしています",
            count(DocState::Preparing)
        ));
    }
    ui.horizontal_wrapped(|ui| {
        if reading.is_some() || count(DocState::Preparing) > 0 {
            ui.add(egui::Spinner::new().size(theme::body()));
        }
        caption(ui, p, &text);
    });
    let closed: Vec<&ChatDoc> = docs
        .iter()
        .filter(|d| {
            d.state == DocState::Missing && (d.key.starts_with("pdf:") || failed.contains(&d.key))
        })
        .collect();
    if !closed.is_empty() {
        let label = format!("開くと聞けるようになる論文 {} 本", closed.len());
        egui::CollapsingHeader::new(RichText::new(label).size(theme::caption()).color(p.accent))
            .id_salt("sheaf_chat_closed")
            .show(ui, |ui| {
                caption(ui, p, "PDF だけの論文は、開いてしばらくすると取り込みます");
                for d in closed {
                    if theme::subtle_button(ui, &d.title).clicked() {
                        crate::library_view::close(this, ui.ctx());
                        crate::state::open_by_id(this, ui.ctx(), &d.key);
                    }
                }
            });
    }
    ready > 0
}

fn question_row(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(16.0);
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).color(p.strong)).wrap());
        });
    ui.add_space(6.0);
}

/// 残した会話の 1 往復。
fn turn(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    d: &SheafDetail,
    t: &ChatTurn,
    mine: bool,
) {
    ui.push_id(("sheaf_turn", t.id), |ui| {
        question_row(ui, p, &t.question);
        crate::sheaf_summary_view::markdown(ui, "answer", &t.answer);
        let used: Vec<_> = t
            .sources
            .iter()
            .filter(|s| t.answer.contains(&format!("[{}]", s.n)))
            .collect();
        for s in used {
            ui.horizontal_wrapped(|ui| {
                caption(ui, p, &format!("[{}]", s.n));
                crate::paper_tools::loc_button(this, ui, p, &s.key, s.loc, &s.quote);
                caption(ui, p, &s.title);
            });
        }
        ui.horizontal_wrapped(|ui| {
            if mine
                && theme::quiet_button(ui, "結論に使う")
                    .on_hover_text(
                        "まとめの編集を開き、今の結論の下に足します。保存するまで変わりません",
                    )
                    .clicked()
            {
                crate::sheaf_summary_view::edit_with(d, &t.answer);
                crate::sheaf_view::show_summary();
            }
            if theme::quiet_button(ui, "コピー").clicked() {
                ui.ctx().copy_text(t.answer.clone());
            }
        });
    });
}

fn send(ctx: &egui::Context, id: i64, question: String) {
    let stream = Stream::default();
    let body = serde_json::to_value(SheafAsk {
        question: question.clone(),
    });
    with(|s| s.asking = Some((question, stream.clone())));
    if let Ok(body) = body {
        stream.start(ctx, format!("/api/sheaves/{id}/chat"), body);
    }
}

pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, d: &SheafDetail) {
    let ctx = ui.ctx().clone();
    sync(&ctx, info.id);
    let (data, error, asking) = with(|s| (s.data.clone(), s.error.clone(), s.asking.clone()));
    if let Some(e) = error {
        ui.label(RichText::new(e).color(p.error));
        if theme::subtle_button(ui, "読み直す").clicked() {
            load(&ctx, info.id);
        }
    }
    let Some(data) = data else {
        ui.horizontal(|ui| {
            ui.spinner();
            caption(ui, p, "読み込み中…");
        });
        return;
    };
    if data.docs.is_empty() {
        theme::empty_state(
            ui,
            "\u{E3E8}",
            "論文を入れると、ここで聞けます",
            "「論文」のタブか、論文の「Sheaf ▾」から入れます。答えには、原文のどこに書いてあるかが付きます",
            None,
        );
        return;
    }
    advance(&ctx, info.id, &data.docs);
    let ready = readiness(this, ui, p, &data.docs);
    for t in &data.turns {
        turn(this, ui, p, d, t, info.mine);
    }
    let mut running = false;
    if let Some((question, stream)) = &asking {
        running = stream.phase().running();
        question_row(ui, p, question);
        crate::ask_view::answer(this, ui, p, stream, "sheaf_chat_answer");
        if stream.phase() == Phase::Done && with(|s| !s.loading) {
            load(&ctx, info.id);
        }
    }
    ui.add_space(14.0);
    // 未解決の点は、そのまま聞ける
    if data.turns.is_empty() && asking.is_none() && !d.body.open_points.is_empty() {
        caption(ui, p, "未解決の点から聞く");
        for o in &d.body.open_points {
            if theme::subtle_button(ui, o).clicked() && ready {
                send(&ctx, info.id, o.clone());
            }
        }
        ui.add_space(8.0);
    }
    let mut input = with(|s| s.input.clone());
    theme::add_text_edit(
        ui,
        TextField::multiline(&mut input)
            .id_salt("sheaf_chat_input")
            .hint_text("この Sheaf の論文に聞く（例: 条件がそろっている値だけを比べると？）")
            .char_limit(MAX_QUESTION_CHARS)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    ui.horizontal_wrapped(|ui| {
        let can = ready && !running && !input.trim().is_empty();
        if theme::primary_button(ui, "聞く", can).clicked() {
            let q = std::mem::take(&mut input).trim().to_string();
            send(&ctx, info.id, q);
        }
        if !data.turns.is_empty()
            && theme::confirm_delete_button(
                ui,
                ("sheaf_chat_clear", info.id),
                "会話を削除",
                "この Sheaf での、あなたの会話をすべて削除します。",
                !running,
            )
        {
            let (ctx, id) = (ctx.clone(), info.id);
            wasm_bindgen_futures::spawn_local(async move {
                match crate::api::delete_sheaf_chat(id).await {
                    Ok(()) => load(&ctx, id),
                    Err(e) => with(|s| s.error = Some(e)),
                }
            });
        }
    });
    caption(
        ui,
        p,
        "この Mac の LLM が答えます。文書も質問も外には送りません。会話はあなただけに見えます",
    );
    with(|s| s.input = input);
}
