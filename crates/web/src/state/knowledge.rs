//! 知識（RAG）の状態と処理。

use eframe::egui;
use paper_reader_shared::{
    KnowledgeAdd, KnowledgeListResponse, MAX_CHAT_ANSWER_CHARS, MAX_CONTEXT_CHARS, clip_context,
};

use super::{ExplainPhase, SharedRef};

/// 解説を知識に登録する操作の状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum KnowledgeAddPhase {
    #[default]
    Idle,
    Adding,
    /// 登録した用語
    Added(String),
    Error(String),
}

/// 知識（RAG）の一覧（設定画面）。
#[derive(Default)]
pub struct Knowledge {
    pub list: Option<KnowledgeListResponse>,
    pub loading: bool,
    pub error: Option<String>,
    /// 次に設定画面を開いたときに読み直す
    pub stale: bool,
}

/// 表示中の解説から、LLM が用語と要点を整理して知識に登録する。
pub fn add_knowledge(this: &SharedRef, ctx: &egui::Context) {
    let (req, seq) = {
        let mut s = this.borrow_mut();
        let paper_id = s.paper_ref().map(|(id, _)| id);
        let Some(sel) = s.selection.clone() else {
            return;
        };
        let e = &mut s.explain;
        if e.phase != ExplainPhase::Done
            || e.markdown.trim().is_empty()
            || e.knowledge_add == KnowledgeAddPhase::Adding
        {
            return;
        }
        e.knowledge_add = KnowledgeAddPhase::Adding;
        let req = KnowledgeAdd {
            mode: sel.mode,
            context: clip_context(&sel.context, &sel.text, MAX_CONTEXT_CHARS),
            text: sel.text,
            explanation: e.markdown.chars().take(MAX_CHAT_ANSWER_CHARS).collect(),
            paper_id,
        };
        (req, e.seq)
    };
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::add_knowledge(&req).await;
        let mut s = this.borrow_mut();
        s.knowledge.stale = true;
        // 別の解説に移っていたら、結果は一覧にだけ反映する
        if s.explain.seq != seq {
            return;
        }
        s.explain.knowledge_add = match result {
            Ok(item) => KnowledgeAddPhase::Added(item.term),
            Err(e) => KnowledgeAddPhase::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 知識の一覧を読み直す。
pub fn refresh_knowledge(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        if s.knowledge.loading {
            return;
        }
        s.knowledge.loading = true;
        s.knowledge.stale = false;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_knowledge().await;
        let mut s = this.borrow_mut();
        s.knowledge.loading = false;
        match result {
            Ok(list) => {
                s.knowledge.list = Some(list);
                s.knowledge.error = None;
            }
            Err(e) => s.knowledge.error = Some(e),
        }
        ctx.request_repaint();
    });
}

/// 知識を 1 件消す。
pub fn delete_knowledge(this: &SharedRef, ctx: &egui::Context, id: i64) {
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_knowledge(id).await;
        let mut s = this.borrow_mut();
        match result {
            Ok(()) => {
                if let Some(list) = &mut s.knowledge.list {
                    list.items.retain(|i| i.id != id);
                }
                s.knowledge.error = None;
            }
            Err(e) => s.knowledge.error = Some(e),
        }
        ctx.request_repaint();
    });
}
