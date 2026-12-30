//! 「この論文」の質問: 論文の中身にも、選んだ図にも、続けて聞ける会話。会話は保存しない。
//!
//! - 図を付けると、その図を大きく出したまま聞く（`/api/figure`）。外すと論文全体への質問（`/api/ask`）
//! - 送り返すこれまでの会話は、同じ相手（同じ図か、論文全体）のものだけ

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, RichText};
use paper_reader_shared::note::note_preview;
use paper_reader_shared::passage::{AskRequest, FigureRequest, MAX_QUESTION_CHARS};
use paper_reader_shared::{ChatMessage, ChatRole};

use crate::assist_stream::{Phase, Stream};
use crate::image_viewer::Figure;
use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

const DESCRIBE: &str = "この図を説明してください";
/// 一覧に出す図の数
const MAX_FIGURES: usize = 30;
const THUMB_HEIGHT: f32 = 72.0;
const PREVIEW_HEIGHT: f32 = 280.0;
/// 図の説明を聞く欄の文字数（`/api/figure` の上限と合わせる）
const MAX_FIGURE_QUESTION: usize = 500;

struct Attached {
    figure: Figure,
    texture: egui::TextureHandle,
}

struct Turn {
    question: String,
    figure: Option<Rc<Attached>>,
    stream: Stream,
}

#[derive(Default)]
struct State {
    turns: Vec<Turn>,
    input: String,
    /// いま聞いている図
    attached: Option<Rc<Attached>>,
    /// 本文の図（読み込めたものから 1 フレームに 1 枚ずつ作る）
    figures: Vec<Rc<Attached>>,
    seen: usize,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 文書が変わったら、答えを止めて空にする。
pub fn reset() {
    with(|s| {
        for t in &s.turns {
            t.stream.clear();
        }
        *s = State::default();
    });
}

fn attach(ctx: &egui::Context, figure: Figure) -> Rc<Attached> {
    let texture = ctx.load_texture("paper_figure", figure.preview.clone(), Default::default());
    Rc::new(Attached { figure, texture })
}

/// 図の拡大表示の「読み解く」から: その図を付けて、説明を頼む。
pub fn explain_figure(this: &SharedRef, ctx: &egui::Context, figure: Figure) {
    crate::paper_tools::open_chat(this);
    let attached = attach(ctx, figure);
    with(|s| s.attached = Some(attached));
    send(ctx, "", String::new());
    this.borrow_mut().tab = crate::state::Tab::Paper;
    crate::dom::raise_sheet(crate::dom::Sheet::Half);
}

/// 同じ相手についての、答えの返った往復。
fn history(s: &State) -> Vec<ChatMessage> {
    let same = |a: &Option<Rc<Attached>>| match (a, &s.attached) {
        (Some(a), Some(b)) => a.figure.image == b.figure.image,
        (None, None) => true,
        _ => false,
    };
    s.turns
        .iter()
        .filter(|t| same(&t.figure) && t.stream.phase() == Phase::Done)
        .flat_map(|t| {
            let question = if t.question.is_empty() {
                DESCRIBE.to_string()
            } else {
                t.question.clone()
            };
            [
                ChatMessage {
                    role: ChatRole::User,
                    content: question,
                },
                ChatMessage {
                    role: ChatRole::Assistant,
                    content: t.stream.text(),
                },
            ]
        })
        .collect()
}

fn send(ctx: &egui::Context, key: &str, question: String) {
    let (stream, path, body) = with(|s| {
        let history = paper_reader_shared::passage::recent_turns(&history(s));
        let stream = Stream::default();
        let (path, body) = match &s.attached {
            Some(a) => (
                "/api/figure",
                serde_json::to_value(FigureRequest {
                    history,
                    image: a.figure.image.clone(),
                    caption: a.figure.caption.clone(),
                    question: question.clone(),
                }),
            ),
            None => (
                "/api/ask",
                serde_json::to_value(AskRequest {
                    question: question.clone(),
                    key: key.to_string(),
                    tag: String::new(),
                    history,
                }),
            ),
        };
        s.turns.push(Turn {
            question,
            figure: s.attached.clone(),
            stream: stream.clone(),
        });
        (stream, path, body)
    });
    if let Ok(body) = body {
        stream.start(ctx, path, body);
    }
}

/// 本文の図が読み込まれていれば、1 枚ずつ一覧に足す。
fn collect_figures(ctx: &egui::Context) {
    let images = crate::dom::figures();
    let total = images.len().min(MAX_FIGURES);
    let next = with(|s| (s.seen < total).then_some(s.seen));
    let Some(i) = next else { return };
    let (el, caption) = &images[i];
    let made = crate::image_viewer::figure(el, caption.clone()).map(|f| attach(ctx, f));
    with(|s| {
        s.seen += 1;
        match made {
            Ok(a) => s.figures.push(a),
            Err(e) => log::warn!("図を一覧にできません: {e}"),
        }
    });
    ctx.request_repaint();
}

fn thumbnail(a: &Attached, height: f32, max_width: f32) -> egui::Image<'static> {
    let size = a.texture.resolution_vec2().max(egui::Vec2::splat(1.0));
    let scale = (height / size.y).min(max_width / size.x);
    egui::Image::from_texture(egui::load::SizedTexture::new(a.texture.id(), size * scale))
}

/// 図の呼び名。図の説明の頭（Figure 2 など）を使い、無ければ並び順で呼ぶ。
fn figure_name(caption: &str, index: usize) -> String {
    let head = caption.split([':', '.', '：']).next().unwrap_or("").trim();
    let numbered = head.chars().count() <= 14 && head.chars().any(|c| c.is_ascii_digit());
    if numbered {
        format!("{head}（{} 枚目の画像）", index + 1)
    } else {
        format!("{} 枚目の画像", index + 1)
    }
}

fn figure_strip(ui: &mut egui::Ui, p: &Palette) {
    let (figures, attached) = with(|s| (s.figures.clone(), s.attached.clone()));
    if figures.is_empty() && attached.is_none() {
        theme_caption(
            ui,
            p,
            "本文の図を押して大きくし、上の「読み解く」を押すと、その図について聞けます",
        );
        return;
    }
    if !figures.is_empty() {
        theme_caption(ui, p, "図を選ぶと、その図について聞けます");
        egui::ScrollArea::horizontal()
            .id_salt("chat_figures")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, f) in figures.iter().enumerate() {
                        let on = attached
                            .as_ref()
                            .is_some_and(|a| a.figure.image == f.figure.image);
                        let button =
                            egui::Button::image(thumbnail(f, THUMB_HEIGHT, 140.0)).selected(on);
                        let r = theme::named(ui.add(button), &figure_name(&f.figure.caption, i));
                        if r.on_hover_text(note_preview(&f.figure.caption, 200))
                            .clicked()
                        {
                            with(|s| s.attached = (!on).then(|| f.clone()));
                        }
                    }
                });
            });
    }
    if let Some(a) = with(|s| s.attached.clone()) {
        ui.add_space(6.0);
        theme::card_with_stroke(ui, egui::Stroke::new(1.5, p.accent), |ui| {
            ui.add(thumbnail(&a, PREVIEW_HEIGHT, ui.available_width()));
            if !a.figure.caption.is_empty() {
                theme_caption(ui, p, &note_preview(&a.figure.caption, 200));
            }
            if theme::subtle_button(ui, "この図を外す（論文全体に聞く）").clicked() {
                with(|s| s.attached = None);
            }
        });
    }
}

fn theme_caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}

fn thread(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    type Row = (String, Option<Rc<Attached>>, Stream);
    let rows: Vec<Row> = with(|s| {
        s.turns
            .iter()
            .map(|t| (t.question.clone(), t.figure.clone(), t.stream.clone()))
            .collect()
    });
    for (i, (question, figure, stream)) in rows.iter().enumerate() {
        ui.push_id(("chat_turn", i), |ui| {
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(p.accent_soft)
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(a) = figure {
                            ui.add(thumbnail(a, 36.0, 60.0));
                        }
                        let text = if question.is_empty() {
                            DESCRIBE
                        } else {
                            question
                        };
                        ui.label(RichText::new(text).color(p.strong));
                    });
                });
            crate::ask_view::answer(this, ui, p, stream, "chat_answer");
        });
    }
}

/// 「質問」の中身。
pub fn panel(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    collect_figures(ui.ctx());
    figure_strip(ui, p);
    thread(this, ui, p);
    ui.add_space(10.0);
    let (attached, running) = with(|s| {
        (
            s.attached.is_some(),
            s.turns.last().is_some_and(|t| t.stream.phase().running()),
        )
    });
    // 論文全体への質問は、本文の取り込みが要る
    if !attached && !crate::paper_tools::ready_to_ask(this, ui, p, key) {
        return;
    }
    let mut input = with(|s| s.input.clone());
    let (hint, limit) = if attached {
        (
            "この図について聞く（例: 青い線は何との比較？）",
            MAX_FIGURE_QUESTION,
        )
    } else {
        (
            "この論文について聞く（例: いちばん大きな制約は？）",
            MAX_QUESTION_CHARS,
        )
    };
    theme::add_text_edit(
        ui,
        TextField::multiline(&mut input)
            .hint_text(hint)
            .char_limit(limit)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    ui.horizontal_wrapped(|ui| {
        let empty = input.trim().is_empty();
        let label = if attached && empty {
            "この図を説明して"
        } else {
            "\u{E3E8} 聞く"
        };
        if theme::primary_button(ui, label, !running && (attached || !empty)).clicked() {
            send(ui.ctx(), key, std::mem::take(&mut input).trim().to_string());
        }
        if with(|s| !s.turns.is_empty()) && theme::subtle_button(ui, "会話を消す").clicked() {
            with(|s| {
                for t in &s.turns {
                    t.stream.clear();
                }
                s.turns.clear();
            });
        }
    });
    theme_caption(
        ui,
        p,
        "会話は保存しません。図の目盛りから読んだ値はおよそのものです",
    );
    with(|s| s.input = input);
}
