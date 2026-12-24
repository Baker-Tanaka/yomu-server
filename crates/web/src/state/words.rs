//! 単語帳と学習ランキングの状態と処理。

use eframe::egui;
use paper_reader_shared::request::Load;
use paper_reader_shared::{WordListResponse, WordNote, WordSort, WordUpsert};

use super::{DictStatus, Shared, SharedRef};

/// 単語帳の一覧の状態。
pub type WordsStatus = Load<WordListResponse>;

/// 単語帳タブの状態。
#[derive(Debug, Clone, Default)]
pub struct Words {
    pub status: WordsStatus,
    /// 次に単語帳タブを表示するときに読み直す
    pub stale: bool,
    /// 見出しの前方一致で絞り込む
    pub query: String,
    pub sort: WordSort,
    /// 削除するために選んだ語
    pub selected: std::collections::BTreeSet<String>,
    /// 追加・編集の入力欄
    pub form_open: bool,
    pub form_word: String,
    pub form_kana: String,
    pub form_meanings: String,
    /// 操作の結果（成功なら true）
    pub message: Option<(bool, String)>,
    pub busy: bool,
    /// 続きを読み込み中
    pub loading_more: bool,
    /// 「検索回数の少ない語を削除」の語数
    pub prune_count: i64,
    pub(super) seq: u64,
}

/// 学習ランキング（単語帳タブの上）。
#[derive(Default)]
pub struct Ranking {
    pub data: Option<paper_reader_shared::RankingResponse>,
    pub loading: bool,
    pub error: Option<String>,
    /// 次に単語帳タブを表示するときに読み直す
    pub stale: bool,
    /// リセットの確認を出している
    pub confirm_reset: bool,
}

/// 単語帳が上限に近い知らせを閉じる（このページを開いている間は出さない）。
pub fn dismiss_store_warning(this: &SharedRef) {
    let mut s = this.borrow_mut();
    s.store_warning = None;
    s.store_warning_dismissed = true;
}

// ───────────── 単語帳 ─────────────

/// 単語帳を読み込む（1 ページ目から）。
pub fn refresh_words(this: &SharedRef, ctx: &egui::Context) {
    let (seq, q, sort) = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        w.stale = false;
        w.seq += 1;
        w.loading_more = false;
        if !matches!(w.status, WordsStatus::Loaded(_)) {
            w.status = WordsStatus::Loading;
        }
        (w.seq, w.query.trim().to_string(), w.sort)
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_words(&q, sort, 0).await;
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.seq != seq {
            return;
        }
        w.status = match result {
            Ok(r) => {
                // 一覧から消えた語は選択からも外す
                w.selected
                    .retain(|word| r.items.iter().any(|i| &i.word == word));
                WordsStatus::Loaded(r)
            }
            Err(e) => WordsStatus::Error(e),
        };
        ctx.request_repaint();
    });
}

/// 単語帳の続きを読み込む。
pub fn words_more(this: &SharedRef, ctx: &egui::Context) {
    let (seq, q, sort, offset) = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        let WordsStatus::Loaded(list) = &w.status else {
            return;
        };
        if w.loading_more || list.items.len() as i64 >= list.total {
            return;
        }
        let offset = list.items.len() as i64;
        w.loading_more = true;
        (w.seq, w.query.trim().to_string(), w.sort, offset)
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_words(&q, sort, offset).await;
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.seq != seq {
            return;
        }
        w.loading_more = false;
        match (result, &mut w.status) {
            (Ok(r), WordsStatus::Loaded(list)) => {
                for item in r.items {
                    if !list.items.iter().any(|i| i.word == item.word) {
                        list.items.push(item);
                    }
                }
                list.total = r.total;
                list.store = r.store;
            }
            (Err(e), _) => w.message = Some((false, e)),
            _ => {}
        }
        ctx.request_repaint();
    });
}

/// 単語帳の語を入力欄に入れて編集する。
pub fn edit_word(this: &SharedRef, note: &WordNote) {
    let mut s = this.borrow_mut();
    let w = &mut s.words;
    w.form_open = true;
    w.form_word = note.word.clone();
    w.form_kana = note.kana.clone().unwrap_or_default();
    w.form_meanings = note.meanings.join("\n");
    w.message = None;
}

/// 入力欄の語を登録する（自分で登録した語は自動では消えない）。
pub fn save_word(this: &SharedRef, ctx: &egui::Context) {
    let upsert = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.busy {
            return;
        }
        w.busy = true;
        w.message = None;
        WordUpsert {
            word: w.form_word.clone(),
            kana: w.form_kana.clone(),
            meanings: w.form_meanings.clone(),
        }
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::save_word(&upsert).await;
        {
            let mut s = this.borrow_mut();
            let w = &mut s.words;
            w.busy = false;
            match result {
                Ok(note) => {
                    w.message = Some((true, format!("「{}」を登録しました", note.word)));
                    w.form_word.clear();
                    w.form_kana.clear();
                    w.form_meanings.clear();
                    w.form_open = false;
                    w.stale = true;
                    let word = note.word.clone();
                    update_shown_note(&mut s, &word, Some(note));
                }
                Err(e) => w.message = Some((false, e)),
            }
        }
        ctx.request_repaint();
    });
}

/// 選んだ語を単語帳から削除する。
pub fn delete_selected_words(this: &SharedRef, ctx: &egui::Context) {
    let words: Vec<String> = {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        if w.busy || w.selected.is_empty() {
            return;
        }
        w.busy = true;
        w.message = None;
        w.selected.iter().cloned().collect()
    };
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_words(words.clone()).await;
        if result.is_ok() {
            let mut s = this.borrow_mut();
            for w in &words {
                update_shown_note(&mut s, w, None);
            }
        }
        after_delete(&this, &ctx, result);
    });
}

/// 検索回数の少ない語から `count` 語を削除する（自分で登録した語は残す）。
pub fn prune_words(this: &SharedRef, ctx: &egui::Context, count: i64) {
    {
        let mut s = this.borrow_mut();
        if s.words.busy {
            return;
        }
        s.words.busy = true;
        s.words.message = None;
        s.store_warning = None;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::prune_words(count).await;
        after_delete(&this, &ctx, result);
    });
}

fn after_delete(
    this: &SharedRef,
    ctx: &egui::Context,
    result: Result<paper_reader_shared::WordDeleteResult, String>,
) {
    {
        let mut s = this.borrow_mut();
        let w = &mut s.words;
        w.busy = false;
        match result {
            Ok(r) => {
                w.selected.clear();
                w.message = Some((true, format!("{} 語を削除しました", r.deleted)));
                if let WordsStatus::Loaded(list) = &mut w.status {
                    list.store = r.store;
                }
                w.stale = true;
            }
            Err(e) => w.message = Some((false, e)),
        }
    }
    ctx.request_repaint();
}

/// 単語帳を変えたら、表示中の辞書の結果にも反映する（`note` が None なら消した）。
fn update_shown_note(s: &mut Shared, word: &str, note: Option<WordNote>) {
    if let DictStatus::Loaded(r) = &mut s.dict
        && r.note_word() == word
    {
        r.note = note;
    }
}

/// 学習ランキングを読み直す。`reset` なら、その時刻（UNIX 秒。0 ならこれまでの全部）から数え直す。
pub fn refresh_ranking(this: &SharedRef, ctx: &egui::Context, reset: Option<i64>) {
    {
        let mut s = this.borrow_mut();
        if s.ranking.loading {
            return;
        }
        s.ranking.loading = true;
        s.ranking.stale = false;
        s.ranking.confirm_reset = false;
    }
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = match reset {
            Some(since) => crate::api::reset_ranking(since).await,
            None => crate::api::fetch_ranking().await,
        };
        let mut s = this.borrow_mut();
        s.ranking.loading = false;
        match result {
            Ok(r) => {
                s.ranking.data = Some(r);
                s.ranking.error = None;
            }
            Err(e) => s.ranking.error = Some(e),
        }
        ctx.request_repaint();
    });
}
