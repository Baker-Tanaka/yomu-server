//! 文法項目タブの状態と処理。

use eframe::egui;
use paper_reader_shared::GrammarTagsResponse;
use paper_reader_shared::request::Load;

use super::SharedRef;

/// 文法項目タブのデータの状態。
pub type GrammarStatus = Load<GrammarTagsResponse>;

/// 文法項目タブの並び順。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GrammarOrder {
    #[default]
    Category,
    Frequency,
}

/// 文法項目の一覧（タグ・出現回数）を読み込む。
pub fn refresh_grammar(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        s.grammar_stale = false;
        if !matches!(s.grammar, GrammarStatus::Loaded(_)) {
            s.grammar = GrammarStatus::Loading;
        }
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_grammar_tags().await;
        this.borrow_mut().grammar = match result {
            Ok(g) => GrammarStatus::Loaded(g),
            Err(e) => GrammarStatus::Error(e),
        };
        ctx.request_repaint();
    });
}
