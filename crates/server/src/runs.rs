//! AI の作業の記録（#127。`/api/sheaves/{id}/runs`）: 作業台に出すものを、操作のたびに残す。
//!
//! - この Mac の AI（[`crate::agent_local`]）と、WebMCP で来た外の AI の両方が、ここに書く
//! - 残すのはサーバーが実際にした・受けたことだけ。頼んだ本人だけが見られる

use std::collections::HashMap;
use std::sync::Mutex;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::agent_run::{AgentRun, AiSeen, RunEntry, RunEvent, RunsResponse};
pub use paper_reader_shared::agent_run::{COPILOT_AI, LOCAL_AI};
use paper_reader_shared::sheaf_body::{QuoteCheck, SheafDraft};
use sqlx::SqlitePool;
use tokio::task::AbortHandle;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_ms;
use crate::error::{AppError, AppResult};

/// 1 つの Sheaf に残す記録の数
pub const KEEP_RUNS: i64 = 10;
/// 外の AI の操作を、同じ作業の続きとみなす間（ミリ秒）
pub const CONTINUE_MS: i64 = 20 * 60 * 1_000;

/// このサーバーで動いている作業（記録の番号 → 止めるための手がかり）。
#[derive(Default)]
pub struct Running(Mutex<HashMap<i64, AbortHandle>>);

impl Running {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, AbortHandle>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn add(&self, id: i64, handle: AbortHandle) {
        let mut map = self.lock();
        map.retain(|_, h| !h.is_finished());
        map.insert(id, handle);
    }

    /// 動いていれば止める。止めたら true。
    fn stop(&self, id: i64) -> bool {
        match self.lock().remove(&id) {
            Some(h) if !h.is_finished() => {
                h.abort();
                true
            }
            _ => false,
        }
    }
}

pub async fn begin(
    pool: &SqlitePool,
    user_id: i64,
    sheaf: i64,
    ai: &str,
    now: i64,
) -> sqlx::Result<i64> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO agent_runs (user_id, sheaf_id, ai, started_ms, updated_ms) VALUES (?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(user_id)
    .bind(sheaf)
    .bind(ai)
    .bind(now)
    .bind(now)
    .fetch_one(pool)
    .await?;
    trim(pool, user_id, sheaf).await?;
    Ok(id)
}

/// サーバーの中の AI の作業を始める。同じ Sheaf で、もう動いていれば None（確かめと開始を 1 つの文で行う）。
pub async fn begin_inside(
    pool: &SqlitePool,
    user_id: i64,
    sheaf: i64,
    ai: &str,
    now: i64,
) -> sqlx::Result<Option<i64>> {
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO agent_runs (user_id, sheaf_id, ai, started_ms, updated_ms)
         SELECT ?1, ?2, ?3, ?4, ?4 WHERE NOT EXISTS
           (SELECT 1 FROM agent_runs WHERE user_id = ?1 AND sheaf_id = ?2 AND ended = 0 AND ai IN (?5, ?6))
         RETURNING id",
    )
    .bind(user_id)
    .bind(sheaf)
    .bind(ai)
    .bind(now)
    .bind(LOCAL_AI)
    .bind(COPILOT_AI)
    .fetch_optional(pool)
    .await?;
    trim(pool, user_id, sheaf).await?;
    Ok(id)
}

/// 古い記録を消す。
async fn trim(pool: &SqlitePool, user_id: i64, sheaf: i64) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM agent_runs WHERE user_id = ?1 AND sheaf_id = ?2 AND id NOT IN
           (SELECT id FROM agent_runs WHERE user_id = ?1 AND sheaf_id = ?2 ORDER BY id DESC LIMIT ?3)",
    )
    .bind(user_id)
    .bind(sheaf)
    .bind(KEEP_RUNS)
    .execute(pool)
    .await?;
    Ok(())
}

/// 外の AI の、続いている作業。無ければ始める。
pub async fn current(
    pool: &SqlitePool,
    user_id: i64,
    sheaf: i64,
    ai: &str,
    now: i64,
) -> sqlx::Result<i64> {
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM agent_runs WHERE user_id = ? AND sheaf_id = ? AND ai = ? AND ended = 0 AND updated_ms >= ?
         ORDER BY id DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(sheaf)
    .bind(ai)
    .bind(now - CONTINUE_MS)
    .fetch_optional(pool)
    .await?;
    match open {
        Some(id) => Ok(id),
        None => begin(pool, user_id, sheaf, ai, now).await,
    }
}

/// この AI の、いちばん新しい続いている作業（どの Sheaf かは問わない）。
pub async fn latest(
    pool: &SqlitePool,
    user_id: i64,
    ai: &str,
    now: i64,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT id FROM agent_runs WHERE user_id = ? AND ai = ? AND ended = 0 AND updated_ms >= ?
         ORDER BY updated_ms DESC, id DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(ai)
    .bind(now - CONTINUE_MS)
    .fetch_optional(pool)
    .await
}

/// 記録を足す（消えた記録・終わった記録には足さない）。
pub async fn note(pool: &SqlitePool, id: i64, now: i64, event: RunEvent) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let row: Option<(i64, String)> =
        sqlx::query_as("SELECT started_ms, entries FROM agent_runs WHERE id = ? AND ended = 0")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((started, entries)) = row else {
        return Ok(());
    };
    let mut run = AgentRun {
        entries: serde_json::from_str(&entries).unwrap_or_default(),
        ..Default::default()
    };
    let at = u32::try_from((now - started).max(0)).unwrap_or(u32::MAX);
    run.push(at, event);
    sqlx::query("UPDATE agent_runs SET entries = ?, updated_ms = ?, ended = ? WHERE id = ?")
        .bind(serde_json::to_string(&run.entries).unwrap_or_else(|_| "[]".into()))
        .bind(now)
        .bind(run.ended())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// まだ同じ記録が無いときだけ残す（Sheaf を何度も読まれても、論文を並べ直さない）。
pub async fn log_once(state: &AppState, id: i64, event: RunEvent) {
    let entries: Option<String> = sqlx::query_scalar("SELECT entries FROM agent_runs WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .unwrap_or_default();
    let known: Vec<RunEntry> = entries
        .and_then(|e| serde_json::from_str(&e).ok())
        .unwrap_or_default();
    let event = event.clipped();
    if !known.iter().any(|e| e.event == event) {
        log(state, id, event).await;
    }
}

/// 記録の失敗で、作業そのものは止めない。
pub async fn log(state: &AppState, id: i64, event: RunEvent) {
    if let Err(e) = note(&state.db, id, now_ms(), event).await {
        tracing::warn!(error = %e, "failed to log the agent run");
    }
}

pub async fn list(pool: &SqlitePool, user_id: i64, sheaf: i64) -> sqlx::Result<Vec<AgentRun>> {
    let rows: Vec<(i64, String, i64, String)> = sqlx::query_as(
        "SELECT id, ai, started_ms, entries FROM agent_runs WHERE user_id = ? AND sheaf_id = ? ORDER BY id DESC",
    )
    .bind(user_id)
    .bind(sheaf)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, ai, started, entries)| AgentRun {
            id,
            sheaf_id: sheaf,
            ai,
            started_at: started / 1_000,
            entries: serde_json::from_str(&entries).unwrap_or_default(),
        })
        .collect())
}

/// サーバーの中で動いていて、再起動で途切れた作業を閉じる（起動のとき）。
pub async fn close_orphans(pool: &SqlitePool, now: i64) -> sqlx::Result<()> {
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM agent_runs WHERE ended = 0 AND ai IN (?, ?)")
            .bind(LOCAL_AI)
            .bind(COPILOT_AI)
            .fetch_all(pool)
            .await?;
    for id in ids {
        let message = "サーバーが起動し直しました。もう一度頼んでください".to_string();
        note(pool, id, now, RunEvent::Failed { message }).await?;
    }
    Ok(())
}

/// 下書きに書いたことを、台に出す形にする。`sent` は AI が送ったもの、`kept` はサーバーに残ったもの。
pub fn draft_events(sent: &SheafDraft, kept: &SheafDraft, finish: bool) -> Vec<RunEvent> {
    let mut out = Vec::new();
    if !sent.columns.is_empty() {
        out.push(RunEvent::Plan {
            columns: sent.columns.iter().map(|c| c.name.clone()).collect(),
        });
    }
    for p in &sent.papers {
        if kept.papers.iter().any(|k| k.key() == p.key()) {
            out.push(RunEvent::Paper {
                key: p.key(),
                title: p.paper.title.clone(),
            });
        }
    }
    for s in &sent.skipped {
        out.push(RunEvent::Skip {
            key: s.id.clone(),
            title: s.title.clone(),
            reason: s.reason.clone(),
        });
    }
    for c in &sent.cells {
        let key = crate::sheaf_draft::key_of(&c.paper);
        let column = paper_reader_shared::normalize_whitespace(&c.column);
        let Some(k) = kept
            .cells
            .iter()
            .find(|k| k.paper == key && k.column == column)
        else {
            continue;
        };
        out.push(RunEvent::Cell {
            paper: key,
            column,
            value: k.value.clone(),
            sure: k.check == QuoteCheck::Matched,
        });
    }
    let charts = [
        (
            "系統図",
            sent.lineage.is_some(),
            kept.lineage.as_ref().map(|l| &l.title),
        ),
        (
            "論文グラフ",
            sent.graph.is_some(),
            kept.graph.as_ref().map(|g| &g.name),
        ),
    ];
    for (what, sent, title) in charts {
        if let (true, Some(title)) = (sent, title) {
            out.push(RunEvent::Chart {
                what: what.into(),
                title: title.clone(),
            });
        }
    }
    if let Some(text) = &sent.conclusion {
        out.push(RunEvent::Conclusion { text: text.clone() });
    }
    if finish {
        out.push(RunEvent::Ready);
    }
    out
}

/// `GET /api/sheaves/{id}/runs`
pub async fn get_runs(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<RunsResponse>> {
    Ok(Json(RunsResponse {
        runs: list(&state.db, user.id, id).await?,
    }))
}

async fn seen(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<AiSeen>> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT ai, MAX(updated_ms) FROM agent_runs WHERE user_id = ? GROUP BY ai")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    let seen = rows
        .into_iter()
        .map(|(ai, ms)| AiSeen { ai, at: ms / 1_000 });
    Ok(seen.collect())
}

/// `GET /api/agent/seen` — どの AI が、最後にいつ動いたか。
pub async fn get_seen(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Vec<AiSeen>>> {
    Ok(Json(seen(&state.db, user.id).await?))
}

/// `POST /api/sheaves/{id}/runs/{run}/stop`
pub async fn post_stop(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, run)): Path<(i64, i64)>,
) -> AppResult<StatusCode> {
    let own = list(&state.db, user.id, id).await?;
    if !own.iter().any(|r| r.id == run) {
        return Err(AppError::NotFound("その作業はありません".into()));
    }
    state.running.stop(run);
    log(&state, run, RunEvent::Stopped).await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "runs_tests.rs"]
mod tests;
