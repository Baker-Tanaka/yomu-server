//! 右ペインの「この論文」タブ: 要点・対訳・図表・請求項・質問・抄読会。
//!
//! どれも「本文を場所つきの段落として取り込む」（doc_text.rs）ことから始まる。取り込みは、要る道具を開いたときか、
//! マイライブラリの論文を開いてしばらくしたときに行う。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::passage::{
    CardEntry, CardField, CardRequest, FigureRequest, IndexState, TranslateRequest,
    TranslatedPassage, loc_label,
};
use paper_reader_shared::patent::{Claim, ClaimRequest, element_label, parse_claims};

use crate::assist_stream::Stream;
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

/// マイライブラリの論文を、開いてから取り込むまでの時間（ミリ秒。すぐ閉じる論文は取り込まない）
const AUTO_INDEX_DELAY_MS: i32 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Card,
    Translation,
    Figure,
    Claims,
    Ask,
    Discuss,
}

#[derive(Default)]
struct State {
    tool: Tool,
    /// いま扱っている文書（変わったら作り直す）
    key: String,
    index: Option<IndexState>,
    busy: bool,
    error: Option<String>,
    card: Vec<CardEntry>,
    card_loaded: bool,
    /// まとめている項目
    making: Option<CardField>,
    pairs: Option<Vec<TranslatedPassage>>,
    /// 続けて訳している
    translating: bool,
    claims: Option<Vec<Claim>>,
    claim_open: Option<u32>,
    claim: Stream,
    figure: Stream,
    figure_caption: String,
    figure_question: String,
    figure_image: String,
    ask: Stream,
    question: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 開く道具を決める。
pub fn show(tool: Tool) {
    with(|s| s.tool = tool);
}

/// 文書が同じときだけ書き換える（待っている間にほかの論文を開いたら捨てる）。
fn with_key(key: &str, f: impl FnOnce(&mut State)) {
    with(|s| {
        if s.key == key {
            f(s);
        }
    });
}

/// 文書が変わったら、前の文書の答えを止めて空にする。
fn sync(key: &str) -> bool {
    with(|s| {
        if s.key == key {
            return false;
        }
        for stream in [&s.claim, &s.figure, &s.ask] {
            stream.clear();
        }
        *s = State {
            tool: s.tool,
            key: key.to_string(),
            ..Default::default()
        };
        true
    })
}

/// 毎フレーム呼ぶ: マイライブラリの論文を開いてしばらくしたら、質問に使えるように取り込んでおく。
pub fn tick(this: &SharedRef, ctx: &egui::Context) {
    let Some((key, title)) = crate::doc_text::current(this) else {
        return;
    };
    if !sync(&key) || !crate::mylib_view::contains(&key) {
        return;
    }
    let (this, ctx) = (this.clone(), ctx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        crate::doc_text::sleep(AUTO_INDEX_DELAY_MS).await;
        if with(|s| s.key == key && s.index.is_none() && !s.busy) {
            // 裏で行うので、失敗しても知らせない（道具を開いたときにやり直す）
            if let Ok(i) = crate::doc_text::index(&this, &key, &title).await {
                with_key(&key, |s| s.index = Some(i));
                ctx.request_repaint();
            }
        }
    });
}

/// 本文を取り込む。終わったら `then` を呼ぶ。
fn ensure_index(
    this: &SharedRef,
    ctx: &egui::Context,
    then: impl FnOnce(&egui::Context) + 'static,
) {
    let Some((key, title)) = crate::doc_text::current(this) else {
        return;
    };
    with(|s| {
        s.busy = true;
        s.error = None;
    });
    let (this, ctx) = (this.clone(), ctx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::doc_text::index(&this, &key, &title).await;
        let ok = r.is_ok();
        with_key(&key, |s| {
            s.busy = false;
            match r {
                Ok(i) => s.index = Some(i),
                Err(e) => s.error = Some(e),
            }
        });
        if ok && with(|s| s.key == key) {
            then(&ctx);
        }
        ctx.request_repaint();
    });
}

/// タブの中身。
pub fn tab(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let Some((key, _)) = crate::doc_text::current(this) else {
        theme::empty_state(
            ui,
            "\u{E0F8}",
            "論文を開くと使えます",
            "要点のまとめ・全文の対訳・図表と請求項の読み解き・質問・抄読会を、ここで使えます",
            None,
        );
        return;
    };
    sync(&key);
    let mut tool = with(|s| s.tool);
    ui.horizontal_wrapped(|ui| {
        for (t, label) in [
            (Tool::Card, "\u{E0F8} 要点"),
            (Tool::Translation, "\u{E4A2} 対訳"),
            (Tool::Figure, "\u{E150} 図表"),
            (Tool::Claims, "\u{E750} 請求項"),
            (Tool::Ask, "\u{E3E8} 質問"),
            (Tool::Discuss, "\u{E17C} 抄読会"),
        ] {
            ui.selectable_value(&mut tool, t, label);
        }
    });
    with(|s| s.tool = tool);
    ui.add_space(8.0);
    if let Some(e) = with(|s| s.error.clone()) {
        ui.label(RichText::new(e).color(p.error));
    }
    if with(|s| s.busy) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("本文を取り込んでいます…").color(p.weak));
        });
    }
    match tool {
        Tool::Card => card(this, ui, p, &key),
        Tool::Translation => translation(this, ui, p, &key),
        Tool::Figure => figure(ui, p),
        Tool::Claims => claims(this, ui, p, &key),
        Tool::Ask => ask(this, ui, p, &key),
        Tool::Discuss => crate::discussion_view::panel(this, ui, p, &key),
    }
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}

/// 本文の場所への印（押すとそこへ移る）。
pub fn loc_button(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    key: &str,
    loc: u32,
    quote: &str,
) {
    let r = ui.add(
        egui::Button::new(
            RichText::new(format!("↗ {}", loc_label(key, loc)))
                .size(theme::caption())
                .color(p.accent),
        )
        .frame(false),
    );
    if r.on_hover_text(quote).clicked() {
        crate::doc_text::jump(this, ui.ctx(), key, loc);
    }
}

// ───────────── 要点 ─────────────

fn card(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    if with(|s| !std::mem::replace(&mut s.card_loaded, true)) {
        let (ctx, key) = (ui.ctx().clone(), key.to_string());
        wasm_bindgen_futures::spawn_local(async move {
            let r = crate::api::fetch_card(&key).await;
            with_key(&key, |s| match r {
                Ok(r) => {
                    s.card = r.entries;
                    if r.index.passages > 0 {
                        s.index = Some(r.index);
                    }
                }
                Err(e) => s.error = Some(e),
            });
            ctx.request_repaint();
        });
    }
    let (entries, making, busy) = with(|s| (s.card.clone(), s.making, s.busy));
    caption(
        ui,
        p,
        "目的・手法・結果・限界を、本文のどこに書いてあるかを付けてまとめます。場所を押すと、その段落へ移ります",
    );
    ui.horizontal_wrapped(|ui| {
        let label = if entries.is_empty() {
            "要点をまとめる"
        } else {
            "まとめ直す"
        };
        if theme::primary_button(ui, label, making.is_none() && !busy).clicked() {
            let again = !entries.is_empty();
            let this2 = this.clone();
            let key = key.to_string();
            ensure_index(this, ui.ctx(), move |ctx| {
                make_card(&this2, ctx, key, again)
            });
        }
        if !entries.is_empty() && theme::subtle_button(ui, "Markdown でコピー").clicked() {
            ui.ctx().copy_text(card_markdown(key, &entries));
        }
    });
    for f in CardField::ALL {
        let entry = entries.iter().find(|e| e.field == f);
        if entry.is_none() && making.is_none() {
            continue;
        }
        ui.add_space(6.0);
        theme::card(ui, |ui| {
            theme::section_title(ui, f.label());
            match entry {
                Some(e) if e.points.is_empty() => {
                    caption(ui, p, "本文から見つかりませんでした");
                }
                Some(e) => {
                    for pt in &e.points {
                        ui.label(RichText::new(format!("・{}", pt.text)).color(p.text));
                        ui.horizontal_wrapped(|ui| {
                            for s in &pt.sources {
                                loc_button(this, ui, p, key, s.loc, &s.quote);
                            }
                            if !pt.unsupported.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "\u{E4E0} {} は根拠の段落に見つかりません。本文で確かめてください",
                                        pt.unsupported.join("・")
                                    ))
                                    .size(theme::caption())
                                    .color(p.error),
                                );
                            }
                        });
                    }
                }
                None if making == Some(f) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        caption(ui, p, "本文を読んでいます…");
                    });
                }
                None => caption(ui, p, "このあとまとめます"),
            }
        });
    }
}

/// 項目を順にまとめる（出来たものから出す）。
fn make_card(_this: &SharedRef, ctx: &egui::Context, key: String, regenerate: bool) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        for field in CardField::ALL {
            if with(|s| s.key != key) {
                return;
            }
            with(|s| {
                s.making = Some(field);
                s.card.retain(|e| e.field != field);
            });
            ctx.request_repaint();
            let r = crate::api::make_card(&CardRequest {
                key: key.clone(),
                field,
                regenerate,
            })
            .await;
            let failed = r.is_err();
            with_key(&key, |s| match r {
                Ok(e) => s.card.push(e),
                Err(e) => s.error = Some(e),
            });
            if failed {
                break;
            }
        }
        with_key(&key, |s| s.making = None);
        ctx.request_repaint();
    });
}

fn card_markdown(key: &str, entries: &[CardEntry]) -> String {
    let mut out = String::new();
    for f in CardField::ALL {
        let Some(e) = entries.iter().find(|e| e.field == f) else {
            continue;
        };
        out.push_str(&format!("## {}\n\n", f.label()));
        for pt in &e.points {
            let locs: Vec<String> = pt.sources.iter().map(|s| loc_label(key, s.loc)).collect();
            out.push_str(&format!("- {}（{}）\n", pt.text, locs.join("、")));
        }
        out.push('\n');
    }
    out
}

// ───────────── 対訳 ─────────────

fn translation(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    caption(
        ui,
        p,
        "全文を段落ごとに訳して、原文と並べます。訳した分は残るので、途中でやめても続きから訳せます",
    );
    let (pairs, translating, busy) = with(|s| (s.pairs.clone(), s.translating, s.busy));
    let Some(pairs) = pairs else {
        if theme::primary_button(ui, "本文を並べる", !busy).clicked() {
            let key = key.to_string();
            ensure_index(this, ui.ctx(), move |ctx| load_pairs(ctx, key));
        }
        layout_section(this, ui, p, key);
        return;
    };
    let done = pairs.iter().filter(|x| !x.translation.is_empty()).count();
    ui.horizontal_wrapped(|ui| {
        if translating {
            ui.spinner();
            if theme::secondary_button(ui, "止める").clicked() {
                with(|s| s.translating = false);
            }
        } else if done < pairs.len() {
            let label = if done == 0 {
                "全文を訳す"
            } else {
                "続きを訳す"
            };
            if theme::primary_button(ui, label, true).clicked() {
                translate_all(ui.ctx(), key.to_string());
            }
        }
        caption(ui, p, &format!("{done} / {} 段落", pairs.len()));
    });
    layout_section(this, ui, p, key);
    let wide = ui.available_width() > 560.0;
    for x in &pairs {
        ui.add_space(6.0);
        theme::card(ui, |ui| {
            loc_button(this, ui, p, key, x.loc, "本文のこの場所へ移ります");
            let original = |ui: &mut egui::Ui| {
                ui.label(RichText::new(&x.text).size(theme::caption()).color(p.weak));
            };
            let translated = |ui: &mut egui::Ui| {
                if x.translation.is_empty() {
                    caption(ui, p, "まだ訳していません");
                } else {
                    ui.label(RichText::new(&x.translation).color(p.text));
                }
            };
            if wide {
                ui.columns(2, |c| {
                    original(&mut c[0]);
                    translated(&mut c[1]);
                });
            } else {
                translated(ui);
                ui.add_space(4.0);
                original(ui);
            }
        });
    }
}

fn load_pairs(ctx: &egui::Context, key: String) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_translation(&key).await;
        with_key(&key, |s| match r {
            Ok(r) => s.pairs = Some(r.items),
            Err(e) => s.error = Some(e),
        });
        ctx.request_repaint();
    });
}

fn translate_all(ctx: &egui::Context, key: String) {
    with(|s| {
        s.translating = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        loop {
            // 止めた・ほかの論文を開いた・全部訳したら終わる
            let next = with(|s| {
                if s.key != key || !s.translating {
                    return None;
                }
                s.pairs
                    .as_ref()?
                    .iter()
                    .find(|x| x.translation.is_empty())
                    .map(|x| x.seq)
            });
            let Some(seq) = next else { break };
            let r = crate::api::translate_passage(&TranslateRequest {
                key: key.clone(),
                seq,
            })
            .await;
            let failed = r.is_err();
            with_key(&key, |s| match r {
                Ok(t) => {
                    if let Some(x) = s
                        .pairs
                        .as_mut()
                        .and_then(|v| v.iter_mut().find(|x| x.seq == seq))
                    {
                        *x = t;
                    }
                }
                Err(e) => s.error = Some(e),
            });
            ctx.request_repaint();
            if failed {
                break;
            }
        }
        with_key(&key, |s| s.translating = false);
        ctx.request_repaint();
    });
}

/// 組版を保った PDF の翻訳（サーバーで使えるときだけ）。
fn layout_section(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    if !key.starts_with("pdf:") {
        return;
    }
    let id = this
        .borrow()
        .paper_ref()
        .and_then(|(id, _)| paper_reader_shared::pdf::pdf_id_of(&id));
    if let Some(id) = id {
        crate::layout_view::section(ui, p, id);
    }
}

// ───────────── 図表 ─────────────

/// 図の拡大表示の「読み解く」から: 画像と説明文を受け取って読み解く。
pub fn explain_figure(this: &SharedRef, ctx: &egui::Context, image: String, caption: String) {
    if let Some((key, _)) = crate::doc_text::current(this) {
        sync(&key);
    }
    with(|s| {
        s.tool = Tool::Figure;
        s.figure_image = image;
        s.figure_caption = caption;
        s.figure_question.clear();
    });
    this.borrow_mut().tab = crate::state::Tab::Paper;
    crate::dom::raise_sheet(crate::dom::Sheet::Half);
    run_figure(ctx);
}

fn run_figure(ctx: &egui::Context) {
    let (stream, req) = with(|s| {
        (
            s.figure.clone(),
            FigureRequest {
                image: s.figure_image.clone(),
                caption: s.figure_caption.clone(),
                question: s.figure_question.clone(),
            },
        )
    });
    match serde_json::to_value(&req) {
        Ok(v) => stream.start(ctx, "/api/figure", v),
        Err(e) => with(|s| s.error = Some(e.to_string())),
    }
}

fn figure(ui: &mut egui::Ui, p: &Palette) {
    caption(
        ui,
        p,
        "本文の図を押して大きくし、上の「読み解く」を押すと、軸・比べ方・読み取れることを説明します。目盛りから読んだ値はおよそのものです",
    );
    let (stream, cap, mut q, has) = with(|s| {
        (
            s.figure.clone(),
            s.figure_caption.clone(),
            s.figure_question.clone(),
            !s.figure_image.is_empty(),
        )
    });
    if !has {
        return;
    }
    if !cap.is_empty() {
        ui.add_space(4.0);
        caption(ui, p, &paper_reader_shared::note::note_preview(&cap, 160));
    }
    stream.show(ui, p, "figure_answer");
    if stream.phase().running() {
        return;
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let w = (ui.available_width() - 90.0).clamp(120.0, 420.0);
        theme::add_text_edit(
            ui,
            TextField::singleline(&mut q)
                .hint_text("特に知りたいこと（例: 青い線は何との比較？）")
                .char_limit(200)
                .desired_width(w),
        );
        if theme::secondary_button(ui, "聞き直す").clicked() {
            with(|s| s.figure_question = q.clone());
            run_figure(ui.ctx());
        }
    });
    with(|s| s.figure_question = q);
}

// ───────────── 請求項 ─────────────

fn claims(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    caption(
        ui,
        p,
        "特許の PDF から請求項を取り出し、どの請求項を引用しているかと構成要件を並べます。侵害や有効性の判断には使えません",
    );
    let (list, busy) = with(|s| (s.claims.clone(), s.busy));
    let Some(list) = list else {
        if theme::primary_button(ui, "請求項を取り出す", !busy).clicked() {
            load_claims(this, ui.ctx(), key.to_string());
        }
        return;
    };
    if list.is_empty() {
        ui.label(
            RichText::new(
                "請求項が見つかりませんでした。特許公報の PDF（文字を選べるもの）を開いてください",
            )
            .color(p.text),
        );
        return;
    }
    let independent = list.iter().filter(|c| c.independent()).count();
    caption(
        ui,
        p,
        &format!("請求項 {} 項（独立請求項 {independent} 項）", list.len()),
    );
    for c in &list {
        ui.add_space(4.0);
        // 引用している請求項の分だけ字下げする（読む順は番号のまま）
        let indent = if c.independent() { 0.0 } else { 16.0 };
        ui.horizontal_top(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| {
                theme::card(ui, |ui| claim_card(ui, p, c, &list));
            });
        });
    }
}

fn load_claims(this: &SharedRef, ctx: &egui::Context, key: String) {
    with(|s| {
        s.busy = true;
        s.error = None;
    });
    let (this, ctx) = (this.clone(), ctx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::doc_text::extract(&this, &key).await;
        with_key(&key, |s| {
            s.busy = false;
            match r {
                Ok(pages) => {
                    let text: Vec<&str> = pages.iter().map(|p| p.text.as_str()).collect();
                    s.claims = Some(parse_claims(&text.join("\n")));
                }
                Err(e) => s.error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

fn claim_card(ui: &mut egui::Ui, p: &Palette, c: &Claim, all: &[Claim]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("請求項 {}", c.number))
                .strong()
                .color(p.strong),
        );
        if c.independent() {
            theme::chip(ui, "独立", p.accent, p.accent_soft);
        } else {
            let refs: Vec<String> = c.refers.iter().map(u32::to_string).collect();
            theme::chip(
                ui,
                &format!("請求項 {} を引用", refs.join("・")),
                p.weak,
                p.accent_soft,
            );
        }
    });
    for (i, e) in c.elements.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(element_label(i)).strong().color(p.accent));
            ui.add(egui::Label::new(RichText::new(e).color(p.text)).wrap());
        });
    }
    let (open, stream) = with(|s| (s.claim_open == Some(c.number), s.claim.clone()));
    if open {
        ui.separator();
        stream.show(ui, p, "claim_answer");
    } else if theme::subtle_button(ui, "読み解く").clicked() {
        let parent: Vec<String> = all
            .iter()
            .filter(|x| c.refers.first() == Some(&x.number))
            .map(|x| x.text.clone())
            .collect();
        let req = ClaimRequest {
            number: c.number,
            text: c.text.clone(),
            parent: parent.join("\n"),
        };
        with(|s| s.claim_open = Some(c.number));
        if let Ok(v) = serde_json::to_value(&req) {
            stream.start(ui.ctx(), "/api/claim", v);
        }
    }
}

// ───────────── 質問 ─────────────

fn ask(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    caption(
        ui,
        p,
        "この論文の中から根拠を探して答えます。持っている論文の全部に聞くときは、論文ライブラリの「質問する」を使います",
    );
    let (index, busy, mut q, stream) =
        with(|s| (s.index.clone(), s.busy, s.question.clone(), s.ask.clone()));
    let Some(index) = index else {
        if theme::primary_button(ui, "この論文を質問に使う", !busy).clicked() {
            let key = key.to_string();
            ensure_index(this, ui.ctx(), move |ctx| wait_embedding(ctx, key));
        }
        return;
    };
    if index.embedded < index.passages {
        ui.horizontal(|ui| {
            ui.spinner();
            caption(
                ui,
                p,
                &format!(
                    "質問できるように準備しています {} / {}",
                    index.embedded, index.passages
                ),
            );
        });
        if !busy && with(|s| !std::mem::replace(&mut s.busy, true)) {
            wait_embedding(ui.ctx(), key.to_string());
        }
    }
    let send =
        crate::ask_view::question_box(ui, &mut q, index.embedded > 0 && !stream.phase().running());
    with(|s| s.question = q.clone());
    if send {
        stream.start(
            ui.ctx(),
            "/api/ask",
            serde_json::json!({ "question": q, "key": key }),
        );
    }
    crate::ask_view::answer(this, ui, p, &stream, "ask_paper");
}

/// 埋め込みがそろうまで、様子を見に行く。
fn wait_embedding(ctx: &egui::Context, key: String) {
    with(|s| s.busy = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        for _ in 0..120 {
            let r = crate::api::fetch_index_state(&key).await;
            if with(|s| s.key != key) {
                return;
            }
            let done = match r {
                Ok(i) => {
                    let done = i.embedded >= i.passages;
                    with(|s| s.index = Some(i));
                    done
                }
                Err(e) => {
                    with(|s| s.error = Some(e));
                    true
                }
            };
            ctx.request_repaint();
            if done {
                break;
            }
            crate::doc_text::sleep(1_500).await;
        }
        with_key(&key, |s| s.busy = false);
        ctx.request_repaint();
    });
}
