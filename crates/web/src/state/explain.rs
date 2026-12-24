//! 解説の状態と処理。

use eframe::egui;
use paper_reader_shared::{
    ExplainRequest, ExplainStyle, ExplainTag, KnowledgeRef, MAX_CONTEXT_CHARS, MAX_TEXT_CHARS,
    Mode, clip_context, sse_event,
};
use web_sys::AbortController;

use super::history::record_history;
use super::{Chat, FEATURES_OFF_MESSAGE, KnowledgeAddPhase, SharedRef, refresh_health};
use crate::dom::{self, SelectionInfo};

/// 解説の進み具合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ExplainPhase {
    #[default]
    Idle,
    /// サーバーへ接続中、または最初の文字を待っている
    Connecting,
    /// 他の解説の生成待ち
    Queued,
    Streaming,
    Done,
    Error(String),
}

impl ExplainPhase {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Connecting | Self::Queued | Self::Streaming)
    }
}

#[derive(Default)]
pub struct Explain {
    pub phase: ExplainPhase,
    /// 受信済みの Markdown
    pub markdown: String,
    /// 解説の対象（表示用）
    pub target: Option<(Mode, String)>,
    /// 解説の種類。新しく選択したら対象に合わせた解説（英語・数式）に戻る
    pub style: ExplainStyle,
    /// サーバーのキャッシュから返された解説か
    pub from_cache: bool,
    /// 英文で検出した文法項目（tags イベント）
    pub tags: Vec<ExplainTag>,
    /// tags イベントを受け取ったか（英文のとき、受け取るまでは「判定中」）
    pub tags_received: bool,
    /// クリックで詳しく表示している文法項目
    pub selected_tag: Option<usize>,
    /// 選んだ文法項目を本文で見つけてハイライトできたか
    pub highlight_found: bool,
    /// 解説に添えた知識（knowledge イベント）
    pub knowledge: Vec<KnowledgeRef>,
    /// この解説を知識に登録する操作の状態
    pub knowledge_add: KnowledgeAddPhase,
    pub chat: Chat,
    /// 解説ごとに増える番号。中止した解説から遅れて届いたイベントを捨てる
    pub(super) seq: u64,
    controller: Option<AbortController>,
}

impl Explain {
    /// 進行中の解説を中止する。
    fn abort(&mut self) {
        if let Some(c) = self.controller.take() {
            c.abort();
        }
        self.seq += 1;
    }

    /// 中止して表示も空にする。
    pub(super) fn reset(&mut self) {
        self.abort();
        self.phase = ExplainPhase::Idle;
        self.markdown.clear();
        self.target = None;
        self.style = ExplainStyle::Standard;
        self.from_cache = false;
        self.clear_tags();
        self.knowledge.clear();
        self.knowledge_add = KnowledgeAddPhase::Idle;
        self.chat.reset();
    }

    fn clear_tags(&mut self) {
        self.tags.clear();
        self.tags_received = false;
        self.selected_tag = None;
        self.highlight_found = false;
        dom::clear_highlight();
    }
}

/// 現在の選択の解説を始める（進行中のものがあれば中止してから）。
/// `regenerate` が true ならキャッシュを使わずに生成し直す。
pub fn start_explain(this: &SharedRef, ctx: &egui::Context, regenerate: bool) {
    // スマホでは解説を読みやすいようシートを全体まで上げる
    dom::raise_sheet(dom::Sheet::Full);
    begin_explain(this, ctx, regenerate);
}

/// 解説を始める（シートの高さは変えない）。
pub(super) fn begin_explain(this: &SharedRef, ctx: &egui::Context, regenerate: bool) {
    let (req, seq, signal) = {
        let mut s = this.borrow_mut();
        let Some(sel) = s.selection.clone() else {
            return;
        };
        s.explain.abort();
        s.explain.markdown.clear();
        s.explain.from_cache = false;
        s.explain.clear_tags();
        s.explain.knowledge.clear();
        s.explain.knowledge_add = KnowledgeAddPhase::Idle;
        s.explain.chat.reset();
        s.explain.target = Some((sel.mode, sel.text.clone()));

        // オフの機能では解説しない（設定を変えたあとなら、使える種類に切り替える）
        if !s.features.allows(sel.mode, s.explain.style) {
            match s.features.default_style(sel.mode) {
                Some(style) => s.explain.style = style,
                None => {
                    s.explain.phase = ExplainPhase::Error(FEATURES_OFF_MESSAGE.into());
                    return;
                }
            }
        }
        if sel.text.chars().count() > MAX_TEXT_CHARS {
            s.explain.phase = ExplainPhase::Error(format!(
                "選択が長すぎます（上限 {MAX_TEXT_CHARS} 文字）。もう少し短く選択してください。"
            ));
            return;
        }
        let controller = match AbortController::new() {
            Ok(c) => c,
            Err(_) => {
                s.explain.phase = ExplainPhase::Error("AbortController を作成できません".into());
                return;
            }
        };
        let signal = controller.signal();
        s.explain.controller = Some(controller);
        s.explain.phase = ExplainPhase::Connecting;
        let req = ExplainRequest {
            mode: sel.mode,
            context: clip_context(&sel.context, &sel.text, MAX_CONTEXT_CHARS),
            text: sel.text,
            regenerate,
            slash: s.show_slash,
            style: s.explain.style,
        };
        (req, s.explain.seq, signal)
    };
    ctx.request_repaint();
    let req_info = SelectionInfo {
        text: req.text.clone(),
        context: req.context.clone(),
        mode: req.mode,
    };
    record_history(this, ctx, &req_info, Vec::new());

    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let on_event = {
            let this = this.clone();
            let ctx = ctx.clone();
            move |ev: paper_reader_shared::SseEvent| {
                if ev.event == sse_event::KNOWLEDGE {
                    let refs: Vec<KnowledgeRef> =
                        serde_json::from_str(&ev.data).unwrap_or_default();
                    let mut s = this.borrow_mut();
                    if s.explain.seq == seq {
                        s.explain.knowledge = refs;
                        ctx.request_repaint();
                    }
                    return;
                }
                if ev.event == sse_event::TAGS {
                    let tags: Vec<ExplainTag> = serde_json::from_str(&ev.data).unwrap_or_default();
                    let ids: Vec<String> = tags.iter().map(|t| t.tag_id.clone()).collect();
                    {
                        let mut s = this.borrow_mut();
                        if s.explain.seq != seq {
                            return;
                        }
                        let e = &mut s.explain;
                        e.tags = tags;
                        e.tags_received = true;
                        e.selected_tag = None;
                        s.grammar_stale = true;
                    }
                    // 履歴に文法項目を残す（出現回数の集計に使う）
                    if !ids.is_empty() {
                        record_history(&this, &ctx, &req_info, ids);
                    }
                    ctx.request_repaint();
                    return;
                }
                let mut s = this.borrow_mut();
                if s.explain.seq != seq {
                    return;
                }
                let e = &mut s.explain;
                match ev.event.as_str() {
                    sse_event::QUEUED => e.phase = ExplainPhase::Queued,
                    sse_event::STARTED => e.phase = ExplainPhase::Connecting,
                    sse_event::CACHED => e.from_cache = true,
                    sse_event::TOKEN => {
                        e.phase = ExplainPhase::Streaming;
                        e.markdown.push_str(&ev.data);
                    }
                    sse_event::DONE => {
                        e.phase = ExplainPhase::Done;
                        e.controller = None;
                    }
                    sse_event::ERROR => {
                        e.phase = ExplainPhase::Error(ev.data);
                        e.controller = None;
                    }
                    _ => {}
                }
                ctx.request_repaint();
            }
        };
        let result = crate::api::stream_explain(&req, &signal, on_event).await;
        // 完了した解説はキャッシュされ、履歴の「解説あり」が変わる
        this.borrow_mut().history_stale = true;

        let failed = {
            let mut s = this.borrow_mut();
            if s.explain.seq != seq || signal.aborted() {
                return;
            }
            let e = &mut s.explain;
            e.controller = None;
            match result {
                Err(msg) => {
                    e.phase = ExplainPhase::Error(msg);
                    true
                }
                // done も error も来ないまま閉じられた
                Ok(()) if e.phase.is_running() => {
                    e.phase = ExplainPhase::Error("サーバーとの接続が途中で切れました".into());
                    true
                }
                Ok(()) => matches!(e.phase, ExplainPhase::Error(_)),
            }
        };
        ctx.request_repaint();
        if failed {
            // LLM が止まっている可能性があるのでステータスを更新する
            refresh_health(&this, &ctx);
        }
    });
}

/// 解説の種類を切り替え、その種類で解説し直す（保存済みならすぐに出る）。同じ種類なら何もしない。
pub fn set_explain_style(this: &SharedRef, ctx: &egui::Context, style: ExplainStyle) {
    {
        let mut s = this.borrow_mut();
        let Some(mode) = s.selection.as_ref().map(|sel| sel.mode) else {
            return;
        };
        if s.explain.style == style || !s.features.allows(mode, style) {
            return;
        }
        s.explain.style = style;
    }
    start_explain(this, ctx, false);
}

/// 進行中の解説を止める（受信済みの部分は残す）。
pub fn stop_explain(this: &SharedRef) {
    let mut s = this.borrow_mut();
    if s.explain.phase.is_running() {
        s.explain.abort();
        s.explain.phase = ExplainPhase::Error("中止しました".into());
    }
}

/// 文法項目のチップをクリックしたとき。もう一度押すと閉じる。
pub fn select_tag(this: &SharedRef, index: usize) {
    let mut s = this.borrow_mut();
    let anchor = s
        .selection
        .as_ref()
        .map(|sel| sel.text.clone())
        .unwrap_or_default();
    let e = &mut s.explain;
    if e.selected_tag == Some(index) {
        e.selected_tag = None;
        e.highlight_found = false;
        dom::clear_highlight();
        return;
    }
    let Some(tag) = e.tags.get(index) else {
        return;
    };
    e.highlight_found = dom::highlight_span(&tag.span, &anchor);
    e.selected_tag = Some(index);
}
