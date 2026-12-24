//! 履歴と、見た論文の一覧の状態と処理。

use eframe::egui;
use paper_reader_shared::request::Load;
use paper_reader_shared::{
    HistoryEntry, HistoryRecord, MAX_CONTEXT_CHARS, MAX_TEXT_CHARS, clip_context,
};

use super::{SharedRef, toast};
use crate::dom::SelectionInfo;

/// 履歴の読み込み状態。
pub type HistoryStatus = Load<Vec<HistoryEntry>>;

/// 履歴タブで表示する範囲。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HistoryScope {
    /// 見た論文の一覧
    #[default]
    Papers,
    /// 表示中の論文の単語・英文
    ThisPaper,
    /// すべての論文の単語・英文
    AllPapers,
}

/// 見た論文の一覧の状態。
pub type PapersStatus = Load<paper_reader_shared::RecentPapersResponse>;

/// 表示中の論文の履歴に追加する（論文を開いていなければ何もしない）。
/// `tags` は英文で検出した文法タグの id（空なら既存の値を残す）。
pub(super) fn record_history(
    this: &SharedRef,
    ctx: &egui::Context,
    info: &SelectionInfo,
    tags: Vec<String>,
) {
    let Some((paper_id, paper_title)) = this.borrow().paper_ref() else {
        return;
    };
    let record = HistoryRecord {
        paper_id,
        paper_title,
        mode: info.mode,
        // 解説のキャッシュキーと揃えるため、解説で送るのと同じ切り詰めをする
        context: clip_context(&info.context, &info.text, MAX_CONTEXT_CHARS),
        text: info.text.clone(),
        tags,
    };
    if record.text.chars().count() > MAX_TEXT_CHARS {
        return;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::post_history(&record).await {
            log::warn!("履歴を保存できません: {e}");
        }
        this.borrow_mut().history_stale = true;
        ctx.request_repaint();
    });
}

/// 履歴を読み込む。
pub fn refresh_history(this: &SharedRef, ctx: &egui::Context) {
    let (seq, paper) = {
        let mut s = this.borrow_mut();
        s.history_stale = false;
        let seq = s.history_seq.issue();
        let paper = match s.history_scope {
            // 見た論文の一覧は refresh_papers で読む
            HistoryScope::Papers => {
                s.papers_stale = true;
                return;
            }
            HistoryScope::ThisPaper => match s.paper_ref() {
                Some((id, _)) => Some(id),
                None => {
                    s.history = HistoryStatus::Loaded(Vec::new());
                    return;
                }
            },
            HistoryScope::AllPapers => None,
        };
        // 読み直しの間も一覧を残す（ちらつかないように）
        if !matches!(s.history, HistoryStatus::Loaded(_)) {
            s.history = HistoryStatus::Loading;
        }
        (seq, paper)
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_history(paper.as_deref()).await;
        let mut s = this.borrow_mut();
        if !s.history_seq.is_latest(seq) {
            return;
        }
        s.history = match result {
            Ok(r) => HistoryStatus::Loaded(r.entries),
            Err(e) => HistoryStatus::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 履歴を 1 件削除する。
pub fn delete_history_entry(this: &SharedRef, ctx: &egui::Context, id: i64) {
    // 先に一覧から消して、すぐ反映されるようにする
    if let HistoryStatus::Loaded(entries) = &mut this.borrow_mut().history {
        entries.retain(|e| e.id != id);
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::delete_history(id).await {
            log::warn!("履歴を削除できません: {e}");
            this.borrow_mut().history_stale = true;
            toast(
                &this,
                &ctx,
                format!("履歴を削除できませんでした: {e}"),
                true,
            );
        }
        ctx.request_repaint();
    });
}

/// 見た論文の一覧を読み込む。
pub fn refresh_papers(this: &SharedRef, ctx: &egui::Context) {
    {
        let mut s = this.borrow_mut();
        s.papers_stale = false;
        if !matches!(s.papers, PapersStatus::Loaded(_)) {
            s.papers = PapersStatus::Loading;
        }
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_papers().await;
        this.borrow_mut().papers = match result {
            Ok(r) => PapersStatus::Loaded(r),
            Err(e) => PapersStatus::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 見た論文から外す（`purge` なら保存した本文と図も消す）。
pub fn delete_recent_paper(this: &SharedRef, ctx: &egui::Context, id: String, purge: bool) {
    if let PapersStatus::Loaded(r) = &mut this.borrow_mut().papers {
        r.papers.retain(|p| p.id != id);
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = crate::api::delete_paper(&id, purge).await {
            log::warn!("論文を一覧から外せません: {e}");
            toast(
                &this,
                &ctx,
                format!("論文を一覧から外せませんでした: {e}"),
                true,
            );
        }
        // キャッシュの使用量も変わるので読み直す
        this.borrow_mut().papers_stale = true;
        ctx.request_repaint();
    });
}
