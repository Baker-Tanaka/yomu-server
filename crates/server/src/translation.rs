//! 全文の対訳（`/api/translation`）: 取り込んだ段落を 1 つずつ訳して残す。画面は原文と並べて見せる。
//! 1 段落ごとに LLM の枠を返すので、訳している間もほかの人の解説は割り込める。

use std::time::Duration;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use paper_reader_shared::passage::{
    BlockRequest, BlockTranslation, TranslateRequest, TranslatedPassage, TranslationResponse,
};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, json_body};
use crate::llm::chat_body;
use crate::my_library::valid_tag_key;
use crate::passages::{self, KeyQuery};
use crate::prompts;

const LLM_WAIT: Duration = Duration::from_secs(90);
const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_TOKENS: u32 = 1_400;

/// 訳し直しが要るかを決める印（モデル・プロンプト・使った用語）。
fn translation_key(model: &str, terms: &str) -> String {
    let mut h = Sha256::new();
    for p in [model, &prompts::translation_system_prompt(), terms] {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    crate::auth::hex(&h.finalize())[..16].to_string()
}

/// `GET /api/translation?key=` — 段落と、訳してある分。
pub async fn get_translation(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<KeyQuery>, QueryRejection>,
) -> AppResult<Json<TranslationResponse>> {
    let key = passages::key_of(query)?;
    let all = passages::of_doc(&state.db, user.id, &key).await?;
    let done: Vec<(i64, String)> = sqlx::query_as(
        "SELECT seq, translation FROM doc_passages WHERE user_id = ? AND item_key = ? AND translation <> ''",
    )
    .bind(user.id)
    .bind(&key)
    .fetch_all(&state.db)
    .await?;
    let mut done: std::collections::HashMap<i64, String> = done.into_iter().collect();
    Ok(Json(TranslationResponse {
        items: all
            .into_iter()
            .map(|f| TranslatedPassage {
                seq: f.seq as usize,
                loc: f.loc,
                translation: done.remove(&f.seq).unwrap_or_default(),
                text: f.text,
            })
            .collect(),
    }))
}

/// `POST /api/translation` — 1 段落を訳す（同じ条件で訳してあればそれを返す）。
pub async fn post_translate(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<TranslateRequest>, JsonRejection>,
) -> AppResult<Json<TranslatedPassage>> {
    let req = json_body(body)?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    let all = passages::of_doc(&state.db, user.id, &key).await?;
    let Some(p) = all.into_iter().find(|f| f.seq == req.seq as i64) else {
        return Err(AppError::NotFound("その段落はありません".into()));
    };
    let terms = crate::glossary::section_for(&state.db, user.id, &p.text).await;
    let cfg = &state.config;
    let mark = translation_key(&cfg.llm_model, &terms);
    let saved: Option<(String, String)> = sqlx::query_as(
        "SELECT translation, translation_key FROM doc_passages WHERE user_id = ? AND item_key = ? AND seq = ?",
    )
    .bind(user.id)
    .bind(&key)
    .bind(p.seq)
    .fetch_optional(&state.db)
    .await?;
    let out = |translation: String| TranslatedPassage {
        seq: req.seq,
        loc: p.loc,
        text: p.text.clone(),
        translation,
    };
    if let Some((t, k)) = saved
        && !t.is_empty()
        && k == mark
    {
        return Ok(Json(out(t)));
    }
    let translation = translate(
        &state,
        &format!("訳す英文:\n\"\"\"\n{}\n\"\"\"{terms}", p.text),
    )
    .await?;
    sqlx::query(
        "UPDATE doc_passages SET translation = ?, translation_key = ?
         WHERE user_id = ? AND item_key = ? AND seq = ? AND text = ?",
    )
    .bind(&translation)
    .bind(&mark)
    .bind(user.id)
    .bind(&key)
    .bind(p.seq)
    .bind(&p.text)
    .execute(&state.db)
    .await?;
    Ok(Json(out(translation)))
}

/// 1 段落として受け取る文章の上限
const MAX_BLOCK_CHARS: usize = 4_000;

fn check_block(text: &str) -> Result<String, String> {
    let text = paper_reader_shared::normalize_whitespace(text);
    match text.chars().count() {
        0 => Err("訳す文章がありません".into()),
        n if n > MAX_BLOCK_CHARS => Err(format!(
            "この段落は長すぎます（{n} 文字。上限 {MAX_BLOCK_CHARS} 文字）。文を選んで解説してください"
        )),
        _ => Ok(text),
    }
}

/// 訳し直しが要るかの印（[`translation_key`]）と文章から作る、保存の鍵。
fn block_key(mark: &str, text: &str) -> String {
    let mut h = Sha256::new();
    for p in [mark, text] {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    crate::auth::hex(&h.finalize())
}

async fn cached_block(pool: &SqlitePool, key: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT translation FROM block_translations WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
}

async fn store_block(pool: &SqlitePool, key: &str, translation: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT OR REPLACE INTO block_translations (key, translation, created_at) VALUES (?, ?, ?)",
    )
    .bind(key)
    .bind(translation)
    .bind(crate::clock::now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

/// `POST /api/translation/block` — 画面で指した段落を訳す（訳してあればそれを返す）。
pub async fn post_block(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<BlockRequest>, JsonRejection>,
) -> AppResult<Json<BlockTranslation>> {
    let text = check_block(&json_body(body)?.text).map_err(AppError::BadRequest)?;
    let terms = crate::glossary::section_for(&state.db, user.id, &text).await;
    let key = block_key(&translation_key(&state.config.llm_model, &terms), &text);
    if let Some(translation) = cached_block(&state.db, &key).await? {
        return Ok(Json(BlockTranslation { translation }));
    }
    let translation =
        translate(&state, &format!("訳す英文:\n\"\"\"\n{text}\n\"\"\"{terms}")).await?;
    store_block(&state.db, &key, &translation).await?;
    Ok(Json(BlockTranslation { translation }))
}

async fn translate(state: &AppState, user_msg: &str) -> AppResult<String> {
    let permit = tokio::time::timeout(LLM_WAIT, state.llm_gate.clone().acquire_owned()).await;
    let Ok(Ok(_permit)) = permit else {
        return Err(AppError::ServiceUnavailable(
            "LLM がほかの処理をしています。少し待ってから続けてください".into(),
        ));
    };
    let cfg = &state.config;
    let body = chat_body(
        &cfg.llm_model,
        &prompts::translation_system_prompt(),
        user_msg,
        None,
        MAX_TOKENS,
        cfg.llm_disable_thinking,
    );
    let url = format!(
        "{}/chat/completions",
        cfg.llm_base_url.trim_end_matches('/')
    );
    let failed = |e: reqwest::Error| {
        AppError::ServiceUnavailable(format!(
            "LLM に問い合わせできませんでした: {}",
            e.without_url()
        ))
    };
    let v: serde_json::Value = state
        .llm_stream_http
        .post(&url)
        .json(&body)
        .timeout(TIMEOUT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?
        .json()
        .await
        .map_err(failed)?;
    let text = v
        .pointer("/choices/0/message/content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .trim_matches('"')
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(AppError::ServiceUnavailable("LLM の訳が空でした".into()));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retranslates_when_the_model_or_terms_change() {
        let a = translation_key("m", "");
        assert_eq!(a, translation_key("m", ""));
        assert_ne!(a, translation_key("m2", ""));
        assert_ne!(a, translation_key("m", "- cell → セル"));
    }

    #[tokio::test]
    async fn a_hovered_paragraph_is_translated_once_and_reused() {
        let pool = crate::test_db::with_users(&[(1, "a", false)]).await;
        let key = block_key("mark", "We propose a model.");
        assert_ne!(key, block_key("mark2", "We propose a model."));
        assert_ne!(key, block_key("mark", "We propose a model!"));
        assert_eq!(cached_block(&pool, &key).await.unwrap(), None);
        store_block(&pool, &key, "モデルを提案する。")
            .await
            .unwrap();
        assert_eq!(
            cached_block(&pool, &key).await.unwrap().as_deref(),
            Some("モデルを提案する。")
        );
    }

    #[test]
    fn only_a_reasonable_paragraph_is_accepted() {
        assert!(check_block("  ").is_err());
        assert!(check_block(&"a".repeat(MAX_BLOCK_CHARS + 1)).is_err());
        assert_eq!(check_block(" Hello\n world ").unwrap(), "Hello world");
    }
}
