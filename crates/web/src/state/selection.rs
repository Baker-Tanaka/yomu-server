//! 選択と、辞書・AI 訳の状態と処理。

use eframe::egui;
use paper_reader_shared::{DictResponse, ExplainStyle, HistoryEntry, Mode, clip_context};
use web_sys::AbortController;

use super::explain::begin_explain;
use super::history::record_history;
use super::{SharedRef, Tab, open_paper, start_explain};
use crate::dom::{self, SelectionInfo};

/// 辞書の検索状態。
#[derive(Debug, Clone, Default)]
pub enum DictStatus {
    /// 単語が選択されていない
    #[default]
    Idle,
    Loading,
    Loaded(DictResponse),
    Error(String),
}

/// 単語の AI 訳・カタカナの読みの問い合わせ状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DictAiPhase {
    #[default]
    Idle,
    Loading,
    Error(String),
}

/// 本文での新しい選択を反映する。単語なら辞書を引いて履歴に残し、自動解説が有効なら解説も始める。
/// 英語・数式・学術のうちオフの機能は、選択しても動かさない（英語がオフなら辞書も引かない）。
pub fn on_select(this: &SharedRef, ctx: &egui::Context, info: SelectionInfo) {
    let english = this.borrow().features.english;
    if info.mode == Mode::Word && english {
        record_history(this, ctx, &info, Vec::new());
    }
    let auto = {
        let mut s = this.borrow_mut();
        s.tab = Tab::Explain;
        s.should_auto_explain(info.mode)
    };
    crate::selection_menu::show_explain(!auto);
    // スマホでは選んでいる間はシートを上げない（つまみで範囲を調整している本文が隠れるため）。
    // 開いていたら「少し」に下げ、上の小さな表示（単語は和訳、英文は「解説する」）にする
    if dom::is_mobile() && dom::sheet() > dom::Sheet::Peek {
        dom::set_sheet(dom::Sheet::Peek);
    }
    apply_selection(this, ctx, info, false);
    if auto {
        // 自動の解説も、シートは下げたまま始める（「見る」で開く）
        begin_explain(this, ctx, false);
    }
}

/// 履歴の項目を再表示する。解説がキャッシュにあればそれも表示する（LLM は呼ばれない）。
pub fn show_history_entry(this: &SharedRef, ctx: &egui::Context, entry: &HistoryEntry) {
    dom::clear_selection();
    let info = SelectionInfo {
        text: entry.text.clone(),
        context: entry.context.clone(),
        mode: entry.mode,
    };
    this.borrow_mut().tab = Tab::Explain;
    apply_selection(this, ctx, info, false);
    // 保存済みの解説は英語・数式の解説なので、その機能がオンのときだけ出す（LLM は呼ばれない）
    let show_cached = {
        let mut s = this.borrow_mut();
        let ok = entry.has_explanation && s.features.allows(entry.mode, ExplainStyle::Standard);
        if ok {
            s.explain.style = ExplainStyle::Standard;
        }
        ok
    };
    if show_cached {
        start_explain(this, ctx, false);
    }
}

/// 直近の単語のメモから、その語をもう一度引く（本文の選択は外す）。
pub fn look_up_word(this: &SharedRef, ctx: &egui::Context, word: &str) {
    dom::clear_selection();
    let info = SelectionInfo {
        text: word.to_string(),
        context: word.to_string(),
        mode: Mode::Word,
    };
    this.borrow_mut().tab = Tab::Explain;
    apply_selection(this, ctx, info, false);
}

/// 入力欄の外でキーボードから貼り付けた文字列。論文の URL・ID なら開き、
/// それ以外は本文で選んだときと同じく辞書を引く・解説する（本文の選択は外し、解説タブを出す）。
pub fn on_paste(this: &SharedRef, ctx: &egui::Context, raw: &str) {
    let Some(pasted) = paper_reader_shared::classify_paste(raw) else {
        return;
    };
    let (text, mode) = match pasted {
        paper_reader_shared::Pasted::Open(url) => {
            open_paper(this, ctx, url);
            return;
        }
        paper_reader_shared::Pasted::Text { text, mode } => (text, mode),
    };
    dom::clear_selection();
    let info = SelectionInfo {
        context: text.clone(),
        text,
        mode,
    };
    let (english, auto) = {
        let mut s = this.borrow_mut();
        s.tab = Tab::Explain;
        (s.features.english, s.should_auto_explain(mode))
    };
    if mode == Mode::Word && english {
        record_history(this, ctx, &info, Vec::new());
    }
    // 貼り付けは本文を見ながらの操作ではないので、スマホでは結果が見えるようシートを上げる
    if dom::is_mobile() && dom::sheet() == dom::Sheet::Peek {
        dom::set_sheet(dom::Sheet::Half);
    }
    apply_selection(this, ctx, info, auto);
}

/// 選択を解除する（本文の選択と右ペインの表示の両方）。
pub fn clear_selection(this: &SharedRef, ctx: &egui::Context) {
    dom::clear_selection();
    let mut s = this.borrow_mut();
    s.selection_seq.issue();
    s.selection = None;
    s.dict = DictStatus::Idle;
    s.abort_dict_ai();
    s.explain.reset();
    ctx.request_repaint();
}

fn apply_selection(this: &SharedRef, ctx: &egui::Context, info: SelectionInfo, explain: bool) {
    let (seq, word) = {
        let mut s = this.borrow_mut();
        let seq = s.selection_seq.issue();
        // 新しい選択が来たら進行中の解説と AI 訳は中止する
        s.explain.reset();
        // 最初に出す解説の種類は、機能の優先順で決める（使える機能が無ければ解説しない）
        s.explain.style = s
            .features
            .default_style(info.mode)
            .unwrap_or(ExplainStyle::Standard);
        s.abort_dict_ai();
        let word = (info.mode == Mode::Word && s.features.english).then(|| info.text.clone());
        s.dict = if word.is_some() {
            DictStatus::Loading
        } else {
            DictStatus::Idle
        };
        s.selection = Some(info);
        (seq, word)
    };
    if explain {
        start_explain(this, ctx, false);
    }
    ctx.request_repaint();

    let Some(word) = word else {
        return;
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_dict(&word).await;
        let wants_ai = {
            let mut s = this.borrow_mut();
            // 応答待ちの間に別の選択が来ていたら、この結果は捨てる
            if !s.selection_seq.is_latest(seq) {
                return;
            }
            let wants_ai = match result {
                Ok(r) => {
                    let wants = r.wants_ai(s.show_kana);
                    s.set_dict(r);
                    wants
                }
                Err(e) => {
                    s.dict = DictStatus::Error(e);
                    false
                }
            };
            ctx.request_repaint();
            wants_ai
        };
        if wants_ai {
            fetch_dict_ai(&this, &ctx);
        }
    });
}

/// 辞書に無い語の訳と、カタカナの読みを AI に頼む（結果は単語帳に保存され、辞書の表示に足す）。
pub fn fetch_dict_ai(this: &SharedRef, ctx: &egui::Context) {
    let (req, seq, signal) = {
        let mut s = this.borrow_mut();
        let Some(sel) = s.selection.clone() else {
            return;
        };
        if sel.mode != Mode::Word || !s.features.english {
            return;
        }
        s.abort_dict_ai();
        let Ok(controller) = AbortController::new() else {
            return;
        };
        let signal = controller.signal();
        s.dict_ai_controller = Some(controller);
        s.dict_ai = DictAiPhase::Loading;
        let req = paper_reader_shared::DictAiRequest {
            word: sel.text.clone(),
            context: clip_context(&sel.context, &sel.text, 600),
        };
        (req, s.selection_seq.latest(), signal)
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_dict_ai(&req, &signal).await;
        let mut s = this.borrow_mut();
        if !s.selection_seq.is_latest(seq) || signal.aborted() {
            return;
        }
        s.dict_ai_controller = None;
        match result {
            Ok(r) => {
                s.dict_ai = DictAiPhase::Idle;
                s.set_dict(r);
            }
            Err(e) => s.dict_ai = DictAiPhase::Error(e),
        }
        ctx.request_repaint();
    });
}
