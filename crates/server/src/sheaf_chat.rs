//! Sheaf ごとの質問（#126。`/api/sheaves/{id}/chat`）: その Sheaf の論文だけから根拠を探して答える。
//!
//! - 問い・結論・比較表も添える（共有された Sheaf では、社外秘を除いた中身だけ）
//! - 根拠にする本文は、聞いた人が取り込んだもの（`doc_passages`）。Sheaf の論文以外は使わない
//! - 会話は聞いた人のものとして残す。途中でやめた・失敗した答えは残さない

use std::collections::HashSet;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::Event;
use paper_reader_shared::passage::{AskSource, MAX_QUESTION_CHARS, recent_turns};
use paper_reader_shared::sheaf_chat::{
    ChatDoc, ChatTurn, DocState, MAX_TURNS, SheafAsk, SheafChat, background, history,
    plain_numbers, settle_citations,
};
use paper_reader_shared::sheaf_sources::{named_papers, spread, without_marks};
use paper_reader_shared::sse_event;
use sqlx::SqlitePool;
use tokio::sync::mpsc;

use crate::AppState;
use crate::ask::{self, Events, MIN_SCORE};
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::explain::{chat_stream_body, send};
use crate::passages::{self, Found};

const EXCERPTS: usize = 8;
/// 1 本の論文から採る数（ほかの論文で枠が埋まらないときは、これより多く採る）
const PER_DOC: usize = 2;
/// 質問とまとめに名前が出てくる論文から、近い順に採る数
const NAMED: usize = 4;
const EXCERPT_CHARS: usize = 5_000;
const MAX_TOKENS: u32 = 900;

/// 見られる Sheaf の論文（鍵と題名）。社外秘のものは、持ち主にだけ見える。
async fn papers(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
) -> AppResult<Vec<(String, String)>> {
    let list = crate::sheaves::list(pool, user).await?;
    let info = list
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| AppError::NotFound("その Sheaf はありません".into()))?;
    Ok(info.papers.into_iter().map(|p| (p.key, p.title)).collect())
}

async fn turns(pool: &SqlitePool, user_id: i64, id: i64) -> sqlx::Result<Vec<ChatTurn>> {
    let rows: Vec<(i64, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, question, answer, sources, created_at FROM sheaf_chats
         WHERE user_id = ? AND sheaf_id = ? ORDER BY id",
    )
    .bind(user_id)
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, question, answer, sources, created_at)| ChatTurn {
            id,
            question,
            answer,
            sources: serde_json::from_str(&sources).unwrap_or_default(),
            created_at,
        })
        .collect())
}

pub(crate) async fn load(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<SheafChat> {
    let mut docs = Vec::new();
    for (key, title) in papers(pool, user, id).await? {
        let state = if passages::readable(pool, user.id, &key).await? {
            DocState::of(&passages::index_state(pool, user.id, &key).await?)
        } else {
            DocState::Missing
        };
        docs.push(ChatDoc { key, title, state });
    }
    Ok(SheafChat {
        turns: turns(pool, user.id, id).await?,
        docs,
    })
}

async fn save(
    pool: &SqlitePool,
    user_id: i64,
    id: i64,
    question: &str,
    answer: &str,
    sources: &[AskSource],
) -> AppResult<()> {
    let sources = serde_json::to_string(sources).map_err(|e| AppError::Internal(e.into()))?;
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO sheaf_chats (user_id, sheaf_id, question, answer, sources, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(id)
    .bind(question)
    .bind(answer)
    .bind(sources)
    .bind(now_secs())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM sheaf_chats WHERE user_id = ?1 AND sheaf_id = ?2 AND id NOT IN
           (SELECT id FROM sheaf_chats WHERE user_id = ?1 AND sheaf_id = ?2 ORDER BY id DESC LIMIT ?3)",
    )
    .bind(user_id)
    .bind(id)
    .bind(MAX_TURNS as i64)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn clear(pool: &SqlitePool, user_id: i64, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sheaf_chats WHERE user_id = ? AND sheaf_id = ?")
        .bind(user_id)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 根拠にする段落: 質問（`vectors` のそれぞれ）に近いものと、名前の出てくる論文（`named`）の中で近いものを、交互に。
async fn gather(
    pool: &SqlitePool,
    user_id: i64,
    keys: &HashSet<String>,
    vectors: &[Vec<f32>],
    named: &[String],
) -> sqlx::Result<Vec<Found>> {
    let mut lists = Vec::new();
    for (i, v) in vectors.iter().enumerate() {
        lists.push(passages::search_within(pool, user_id, v, keys, EXCERPTS, EXCERPTS).await?);
        if i == 0 && !named.is_empty() {
            let only = named.iter().cloned().collect();
            lists.push(passages::search_within(pool, user_id, v, &only, NAMED, 1).await?);
        }
    }
    for list in &mut lists {
        list.retain(|f| f.score >= MIN_SCORE);
    }
    Ok(spread(
        &lists,
        |f| (f.key.clone(), f.seq),
        PER_DOC,
        EXCERPTS,
    ))
}

/// `GET /api/sheaves/{id}/chat`
pub async fn get_chat(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<SheafChat>> {
    Ok(Json(load(&state.db, &user, id).await?))
}

/// `DELETE /api/sheaves/{id}/chat` — 自分の会話を消す。
pub async fn delete_chat(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    clear(&state.db, user.id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/sheaves/{id}/chat`（SSE。根拠は sources）
pub async fn post_chat(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<SheafAsk>, JsonRejection>,
) -> AppResult<Events> {
    let question = json_body(body)?.question.trim().to_string();
    if question.is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
        return Err(AppError::BadRequest(format!(
            "質問は 1〜{MAX_QUESTION_CHARS} 文字で入れてください"
        )));
    }
    if state.config.embed_model.is_empty() {
        return Err(AppError::BadRequest(
            "質問は使えません（.env の EMBED_MODEL が空です）".into(),
        ));
    }
    let titles = papers(&state.db, &user, id).await?;
    let keys: HashSet<String> = titles.iter().map(|t| t.0.clone()).collect();
    let past = recent_turns(&history(&turns(&state.db, user.id, id).await?));
    let detail = crate::sheaf_content::detail(&state.db, &user, id).await?;
    let joined = ask::search_text(&question, &past);
    let known = background(&detail.body, &titles, &joined);
    let vectors = ask::question_vectors(&state, &question, &past).await?;
    let named = named_papers(&format!("{question}\n{known}"), &titles);
    let found = gather(&state.db, user.id, &keys, &vectors, &named).await?;
    if found.is_empty() && known.is_empty() {
        return Err(AppError::NotFound(
            "この Sheaf の論文に、質問に近い文章がありませんでした。論文の本文を取り込んでから、もう一度聞いてください".into(),
        ));
    }
    let (excerpts, n) = passages::numbered(&found, EXCERPT_CHARS, true);
    let sources = ask::sources_of(&found[..n], &question);
    let terms =
        crate::glossary::section_for(&state.db, user.id, &format!("{question}\n{excerpts}")).await;
    let cfg = &state.config;
    let mut llm = chat_stream_body(
        &cfg.llm_model,
        &format!(
            "{}\n- 「この Sheaf の中身」は、利用者がまとめている途中の問い・結論・表です。使うときは「まとめによると」と書き、番号は付けない。\n- 番号は、その文の論文から取った抜粋にだけ付ける。まとめに出てくる論文の抜粋があれば、抜粋で確かめて、その番号を付ける。\n- 答えに関わる抜粋が複数の論文にあれば、1 本に絞らず、論文ごとに分けて書く。\n- 抜粋に無くても、まとめの表に答えがあれば、それを答える。「抜粋はありません」と書いたあとに答えを続けない。\n-（未確認）とある値は、確かめていない値だと書く。",
            ask::SYSTEM
        ),
        &format!("この Sheaf の中身:\n{known}\n抜粋:\n{excerpts}{terms}\n\n質問: {question}"),
        MAX_TOKENS,
        cfg.llm_disable_thinking,
    );
    ask::push_history(&mut llm, &past);
    let cited: Vec<(String, String)> = found[..n]
        .iter()
        .map(|f| {
            let title = titles.iter().find(|t| t.0 == f.key);
            (
                title.map_or(f.title.clone(), |t| t.1.clone()),
                f.text.clone(),
            )
        })
        .collect();
    let names: Vec<String> = titles.iter().map(|t| t.1.clone()).collect();
    let data = serde_json::to_string(&sources).map_err(|e| AppError::Internal(e.into()))?;
    let (tx, rx) = mpsc::channel::<Event>(64);
    tokio::spawn(async move {
        if send(&tx, sse_event::SOURCES, &data).await.is_err() {
            return;
        }
        let Some(answer) = ask::generate(&state, &llm, &tx).await else {
            return;
        };
        let answer = settle_citations(&plain_numbers(&without_marks(&answer)), &cited, &names);
        // 画面が読み直したときに載っているよう、残してから終わりを知らせる
        if let Err(e) = save(&state.db, user.id, id, &question, &answer, &sources).await {
            tracing::warn!(error = %e, "failed to keep the sheaf chat");
        }
        let _ = send(&tx, sse_event::DONE, "").await;
    });
    Ok(ask::respond(rx))
}

#[cfg(test)]
#[path = "sheaf_chat_tests.rs"]
mod tests;
