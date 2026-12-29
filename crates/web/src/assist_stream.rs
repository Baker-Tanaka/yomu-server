//! LLM の答えを届いた分から見せる部品（質問・図表・請求項の読み解きで共通）。

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, RichText};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use paper_reader_shared::{normalize_math_delimiters, sse_event};
use web_sys::AbortController;

use crate::theme::{self, Palette};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Connecting,
    /// ほかの処理が終わるのを待っている
    Queued,
    Streaming,
    Done,
    Error(String),
}

impl Phase {
    pub fn running(&self) -> bool {
        matches!(self, Self::Connecting | Self::Queued | Self::Streaming)
    }
}

#[derive(Default)]
struct Inner {
    phase: Phase,
    text: String,
    /// 根拠（`sources` イベントの JSON）
    sources: String,
    controller: Option<AbortController>,
    seq: u64,
    cache: CommonMarkCache,
}

/// 1 つの答え。
#[derive(Clone, Default)]
pub struct Stream(Rc<RefCell<Inner>>);

impl Stream {
    pub fn phase(&self) -> Phase {
        self.0.borrow().phase.clone()
    }

    pub fn text(&self) -> String {
        self.0.borrow().text.clone()
    }

    pub fn sources(&self) -> String {
        self.0.borrow().sources.clone()
    }

    /// 止めて、空にする。
    pub fn clear(&self) {
        let mut s = self.0.borrow_mut();
        if let Some(c) = s.controller.take() {
            c.abort();
        }
        s.seq += 1;
        s.phase = Phase::Idle;
        s.text.clear();
        s.sources.clear();
    }

    /// 前の答えを止めて、聞き直す。
    pub fn start(&self, ctx: &egui::Context, path: impl Into<String>, body: serde_json::Value) {
        self.clear();
        let path = path.into();
        let Ok(controller) = AbortController::new() else {
            self.0.borrow_mut().phase = Phase::Error("通信を始められません".into());
            return;
        };
        let signal = controller.signal();
        let seq = {
            let mut s = self.0.borrow_mut();
            s.controller = Some(controller);
            s.phase = Phase::Connecting;
            s.seq
        };
        let (this, ctx) = (self.clone(), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let r = {
                let (this, ctx) = (this.clone(), ctx.clone());
                crate::api::stream_assist(&path, &body, &signal, move |ev| {
                    let mut s = this.0.borrow_mut();
                    if s.seq != seq {
                        return;
                    }
                    match ev.event.as_str() {
                        sse_event::QUEUED => s.phase = Phase::Queued,
                        sse_event::STARTED => s.phase = Phase::Streaming,
                        sse_event::SOURCES => s.sources = ev.data,
                        sse_event::TOKEN => {
                            s.phase = Phase::Streaming;
                            s.text.push_str(&ev.data);
                        }
                        sse_event::DONE => s.phase = Phase::Done,
                        sse_event::ERROR => s.phase = Phase::Error(ev.data),
                        _ => {}
                    }
                    ctx.request_repaint();
                })
                .await
            };
            let mut s = this.0.borrow_mut();
            if s.seq == seq {
                match r {
                    Err(e) => s.phase = Phase::Error(e),
                    // 終わりの知らせが来ないまま切れた
                    Ok(()) if s.phase.running() => {
                        s.phase = Phase::Error("答えが途中で終わりました".into());
                    }
                    Ok(()) => {}
                }
                s.controller = None;
            }
            ctx.request_repaint();
        });
    }

    /// 答えと状態を出す。
    pub fn show(&self, ui: &mut egui::Ui, p: &Palette, id: &str) {
        let phase = self.phase();
        let waiting = match &phase {
            Phase::Connecting => Some("読んでいます…"),
            Phase::Queued => Some("ほかの処理が終わるのを待っています…"),
            Phase::Streaming if self.0.borrow().text.is_empty() => Some("書き始めています…"),
            _ => None,
        };
        if let Some(w) = waiting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(w).color(p.weak));
            });
        }
        {
            let text = normalize_math_delimiters(&self.0.borrow().text).into_owned();
            let mut s = self.0.borrow_mut();
            if !text.is_empty() {
                ui.push_id(id, |ui| {
                    CommonMarkViewer::new()
                        .render_math_fn(Some(&crate::math_view::show))
                        .show(ui, &mut s.cache, &text);
                });
            }
        }
        // 答えの中のリンクは、http・https のものだけを開く
        ui.ctx().output_mut(|o| {
            o.commands.retain(|c| match c {
                egui::OutputCommand::OpenUrl(u) => {
                    paper_reader_shared::note::is_safe_link(&u.url) || u.url.starts_with('/')
                }
                _ => true,
            });
        });
        match &phase {
            Phase::Error(e) => {
                ui.label(RichText::new(e).color(p.error));
            }
            p2 if p2.running() && theme::subtle_button(ui, "やめる").clicked() => {
                // そこまでの答えと根拠は残す
                let (text, sources) = (self.text(), self.sources());
                self.clear();
                let mut s = self.0.borrow_mut();
                s.text = text;
                s.sources = sources;
                s.phase = Phase::Done;
            }
            _ => {}
        }
    }
}
