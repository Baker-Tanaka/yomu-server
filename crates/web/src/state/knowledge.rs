//! 前に登録した知識（RAG）の一覧。新しい登録は無い（Sheaf の「質問」に代わった）。

use eframe::egui;
use paper_reader_shared::KnowledgeListResponse;

use super::SharedRef;

/// 知識（RAG）の一覧（設定画面）。
#[derive(Default)]
pub struct Knowledge {
    pub list: Option<KnowledgeListResponse>,
    pub loading: bool,
    pub error: Option<String>,
    /// 次に設定画面を開いたときに読み直す
    pub stale: bool,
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
