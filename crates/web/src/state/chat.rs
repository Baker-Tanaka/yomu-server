//! 解説のあとのチャットの状態と処理。

use eframe::egui;
use paper_reader_shared::{
    ChatMessage, ChatRequest, ChatRole, MAX_CHAT_ANSWER_CHARS, MAX_CHAT_QUESTION_CHARS,
    MAX_CONTEXT_CHARS, WebSource, clip_context, recent_chat_messages, sse_event,
};
use web_sys::AbortController;

use super::{ExplainPhase, HealthStatus, SharedRef, refresh_health};
use crate::dom;

/// 解説のあとのチャット（続けて質問する）。対象の解説と一緒に消え、保存はしない。
#[derive(Default)]
pub struct Chat {
    pub open: bool,
    /// 質問と回答が交互。回答待ち・失敗のあいだは最後が質問
    pub turns: Vec<ChatMessage>,
    /// 生成中の回答（失敗したときは受信できた分）
    pub answer: String,
    pub phase: ExplainPhase,
    /// 次の描画で最後の質問が上に来るようにスクロールする（質問がまだ無ければチャットを見せる）
    pub scroll_to_question: bool,
    /// 次の描画で質問欄にフォーカスを移す
    pub focus_input: bool,
    /// 質問欄に戻す文字（回答が届く前に止めた質問）
    pub restore_input: Option<String>,
    /// 質問の前に Web 検索する（切り替えは別の対象を選んでも残す）
    pub web_search: bool,
    /// 生成中の回答のための Web 検索の出典
    pub pending_sources: Vec<WebSource>,
    /// 回答（turns の番号）ごとの Web 検索の出典
    pub sources: Vec<(usize, Vec<WebSource>)>,
    /// 質問ごとに増える番号（中止した回答の遅れて届いたイベントを捨てる）
    seq: u64,
    controller: Option<AbortController>,
}

impl Chat {
    fn abort(&mut self) {
        if let Some(c) = self.controller.take() {
            c.abort();
        }
        self.seq += 1;
    }

    pub(super) fn reset(&mut self) {
        self.abort();
        *self = Self {
            seq: self.seq,
            web_search: self.web_search,
            ..Self::default()
        };
    }

    /// 回答を確定する。
    fn finish(&mut self) {
        self.controller = None;
        if self.answer.trim().is_empty() {
            self.phase = ExplainPhase::Error("回答が空でした".into());
            return;
        }
        if !self.pending_sources.is_empty() {
            self.sources
                .push((self.turns.len(), std::mem::take(&mut self.pending_sources)));
        }
        self.turns.push(ChatMessage {
            role: ChatRole::Assistant,
            content: std::mem::take(&mut self.answer),
        });
        self.phase = ExplainPhase::Idle;
    }
}

/// チャットを開く（閉じても会話は残る）。
pub fn open_chat(this: &SharedRef) {
    // スマホでは会話を読みやすいようシートを全体まで上げる
    dom::raise_sheet(dom::Sheet::Full);
    let mut s = this.borrow_mut();
    let chat = &mut s.explain.chat;
    chat.open = true;
    chat.focus_input = true;
    chat.scroll_to_question = true;
}

pub fn close_chat(this: &SharedRef) {
    this.borrow_mut().explain.chat.open = false;
}

/// 続けて質問する。受け付けたら true（回答の生成中・空の質問は受け付けない）。
/// 直前の質問が失敗していたら、その質問は置き換える。
pub fn send_chat(this: &SharedRef, ctx: &egui::Context, question: &str) -> bool {
    let question: String = question
        .trim()
        .chars()
        .take(MAX_CHAT_QUESTION_CHARS)
        .collect();
    let (req, seq, signal) = {
        let mut s = this.borrow_mut();
        let Some(sel) = s.selection.clone() else {
            return false;
        };
        if question.is_empty() || s.explain.phase.is_running() || s.explain.chat.phase.is_running()
        {
            return false;
        }
        let Ok(controller) = AbortController::new() else {
            return false;
        };
        let signal = controller.signal();
        let explanation: String = s
            .explain
            .markdown
            .chars()
            .take(MAX_CHAT_ANSWER_CHARS)
            .collect();
        let style = s.explain.style;
        let web_available = matches!(&s.health, HealthStatus::Ok(h) if h.web_search);
        let key = s.item_key().unwrap_or_default();
        let chat = &mut s.explain.chat;
        chat.abort();
        chat.pending_sources.clear();
        if chat.turns.last().is_some_and(|t| t.role == ChatRole::User) {
            chat.turns.pop();
        }
        chat.turns.push(ChatMessage {
            role: ChatRole::User,
            content: question,
        });
        chat.answer.clear();
        chat.phase = ExplainPhase::Connecting;
        chat.controller = Some(controller);
        chat.scroll_to_question = true;
        let req = ChatRequest {
            mode: sel.mode,
            context: clip_context(&sel.context, &sel.text, MAX_CONTEXT_CHARS),
            text: sel.text,
            explanation,
            style,
            messages: recent_chat_messages(&chat.turns).to_vec(),
            web_search: web_available && chat.web_search,
            key,
        };
        (req, chat.seq, signal)
    };
    ctx.request_repaint();

    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let on_event = {
            let this = this.clone();
            let ctx = ctx.clone();
            move |ev: paper_reader_shared::SseEvent| {
                let mut s = this.borrow_mut();
                let chat = &mut s.explain.chat;
                if chat.seq != seq {
                    return;
                }
                match ev.event.as_str() {
                    sse_event::QUEUED => chat.phase = ExplainPhase::Queued,
                    sse_event::STARTED => chat.phase = ExplainPhase::Connecting,
                    sse_event::TOKEN => {
                        chat.phase = ExplainPhase::Streaming;
                        chat.answer.push_str(&ev.data);
                    }
                    sse_event::SOURCES => {
                        chat.pending_sources = serde_json::from_str(&ev.data).unwrap_or_default();
                    }
                    sse_event::DONE => chat.finish(),
                    sse_event::ERROR => {
                        chat.phase = ExplainPhase::Error(ev.data);
                        chat.controller = None;
                    }
                    _ => {}
                }
                ctx.request_repaint();
            }
        };
        let result = crate::api::stream_chat(&req, &signal, on_event).await;
        let failed = {
            let mut s = this.borrow_mut();
            let chat = &mut s.explain.chat;
            if chat.seq != seq || signal.aborted() {
                return;
            }
            chat.controller = None;
            match result {
                Err(msg) => chat.phase = ExplainPhase::Error(msg),
                // done も error も来ないまま閉じられた
                Ok(()) if chat.phase.is_running() => {
                    chat.phase = ExplainPhase::Error("サーバーとの接続が途中で切れました".into());
                }
                Ok(()) => {}
            }
            matches!(chat.phase, ExplainPhase::Error(_))
        };
        ctx.request_repaint();
        if failed {
            refresh_health(&this, &ctx);
        }
    });
    true
}

/// 回答の生成を止める。受信できた分は残し、まだ何も無ければ質問を入力欄に戻す。
pub fn stop_chat(this: &SharedRef) {
    let mut s = this.borrow_mut();
    let chat = &mut s.explain.chat;
    if !chat.phase.is_running() {
        return;
    }
    chat.abort();
    if chat.answer.trim().is_empty() {
        chat.restore_input = chat.turns.pop().map(|t| t.content);
        chat.answer.clear();
        chat.phase = ExplainPhase::Idle;
    } else {
        chat.finish();
    }
}
