//! 調査の記録（`/api/agent/research`）: エージェントへの 1 回の依頼で、何を採り、何を見送ったかを理由つきで残す。
//!
//! - 論文は 1 件ずつ取り込む（画面の「3/8」は本当の進み具合になる）
//! - 元に戻すときは、その取り込みで新しく増えたものだけを消す。前からあった論文・あとで利用者が書き換えたものは残す

use std::collections::HashMap;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::agent::{
    Decision, MAX_REASON_CHARS, MAX_RESEARCH_SUMMARY_CHARS, MAX_SKIPPED, Research, ResearchItem,
    ResearchList, ResearchPaper, ResearchStart, ResearchStarted, UndoResult, agent_name,
};
use paper_reader_shared::ai_import::{
    ImportItemResult, ImportManifest, ImportTarget, MAX_IMPORT_PAPERS, check_manifest,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::read_later::clean_text;

const MAX_TITLE_CHARS: usize = 500;
/// 1 人が残せる調査の数（超えたら古いものから消す。取り込んだ論文は消えない）
const MAX_RESEARCHES: i64 = 500;

fn missing() -> AppError {
    AppError::NotFound("その調査はありません".into())
}

/// 調査を始める（見送った論文と理由も残す）。番号を返す。
pub async fn start(pool: &SqlitePool, user_id: i64, req: &ResearchStart) -> AppResult<i64> {
    let purpose = clean_text(
        &req.purpose,
        paper_reader_shared::ai_import::MAX_PURPOSE_CHARS,
    );
    if purpose.is_empty() {
        return Err(AppError::BadRequest(
            "調べものの説明（purpose）がありません".into(),
        ));
    }
    let summary: String = req
        .summary
        .trim()
        .chars()
        .take(MAX_RESEARCH_SUMMARY_CHARS)
        .collect();
    let mut tx = pool.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO researches (user_id, ai, purpose, summary, created_at) VALUES (?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(user_id)
    .bind(agent_name(&req.ai))
    .bind(&purpose)
    .bind(summary)
    .bind(now_secs())
    .fetch_one(&mut *tx)
    .await?;
    for (seq, s) in req.skipped.iter().take(MAX_SKIPPED).enumerate() {
        let id_in_url = paper_reader_shared::paper_packet::openable_id(&s.id).unwrap_or_default();
        // マイライブラリ・「前に見送った」と比べられるよう、版の番号を外す
        let key = crate::arxiv::base_id(&id_in_url);
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM my_library WHERE user_id = ? AND paper_id = ?)",
        )
        .bind(user_id)
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
        let decision = match (owned, s.by_user) {
            (true, _) => Decision::Owned,
            (_, true) => Decision::SkippedByUser,
            _ => Decision::SkippedByAi,
        };
        sqlx::query(
            "INSERT INTO research_items (research_id, user_id, seq, item_key, title, decision, reason, ai_reason) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user_id)
        .bind(seq as i64)
        .bind(key)
        .bind(clean_text(&s.title, MAX_TITLE_CHARS))
        .bind(decision.as_str())
        .bind(clean_text(&s.reason, MAX_REASON_CHARS))
        .bind(clean_text(&s.ai_reason, MAX_REASON_CHARS))
        .execute(&mut *tx)
        .await?;
    }
    for table in [
        "research_items WHERE user_id = ?1 AND research_id",
        "researches WHERE user_id = ?1 AND id",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} NOT IN (SELECT id FROM researches WHERE user_id = ?1 ORDER BY id DESC LIMIT ?2)"
        )))
        .bind(user_id)
        .bind(MAX_RESEARCHES)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// 自分の、まだ元に戻していない調査の AI の名前と調べもの。
async fn open_research(pool: &SqlitePool, user_id: i64, id: i64) -> AppResult<(String, String)> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT ai, purpose, undone_at FROM researches WHERE id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    match row {
        None => Err(missing()),
        Some((_, _, undone)) if undone > 0 => Err(AppError::Conflict(
            "この調査の取り込みは、もう元に戻してあります".into(),
        )),
        Some((ai, purpose, _)) => Ok((ai, purpose)),
    }
}

async fn tags_of(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT tag FROM paper_tags WHERE user_id = ? AND item_key = ?")
        .bind(user_id)
        .bind(key)
        .fetch_all(pool)
        .await
}

async fn note_of(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT body FROM paper_notes WHERE user_id = ? AND item_key = ?")
        .bind(user_id)
        .bind(key)
        .fetch_optional(pool)
        .await
}

/// (マイライブラリにあるか, この AI と調べものの経緯があるか)
async fn known(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    ai: &str,
    purpose: &str,
) -> sqlx::Result<(bool, bool)> {
    sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM my_library WHERE user_id = ?1 AND paper_id = ?2),
                EXISTS (SELECT 1 FROM paper_origins WHERE user_id = ?1 AND item_key = ?2 AND ai = ?3 AND purpose = ?4)",
    )
    .bind(user_id)
    .bind(key)
    .bind(ai)
    .bind(purpose)
    .fetch_one(pool)
    .await
}

/// 論文を 1 件取り込み、増えたものを控える。取り込めない論文は、理由つきの結果で返す（Err は調査が無いなど）。
pub async fn add_paper(
    pool: &SqlitePool,
    user_id: i64,
    id: i64,
    req: &ResearchPaper,
) -> AppResult<ImportItemResult> {
    let (ai, purpose) = open_research(pool, user_id, id).await?;
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM research_items WHERE research_id = ? AND decision = 'adopted'",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    if n >= MAX_IMPORT_PAPERS as i64 {
        return Err(AppError::BadRequest(format!(
            "1 つの調査で取り込めるのは {MAX_IMPORT_PAPERS} 件までです"
        )));
    }
    let checked = check_manifest(&ImportManifest {
        ai: ai.clone(),
        purpose: purpose.clone(),
        papers: vec![req.paper.clone()],
        lineage: String::new(),
    })
    .map_err(AppError::BadRequest)?;
    let key = match checked.papers.first() {
        Some(Ok(p)) => match &p.target {
            ImportTarget::Paper(k) => Some(k.clone()),
            ImportTarget::Pdf(_) => None,
        },
        _ => None,
    };
    let before = match &key {
        Some(k) => Some((
            known(pool, user_id, k, &ai, &purpose).await?,
            tags_of(pool, user_id, k).await?,
            note_of(pool, user_id, k).await?,
        )),
        None => None,
    };
    let result = crate::ai_import::import(pool, user_id, 0, checked, HashMap::new()).await?;
    let item = result
        .items
        .into_iter()
        .next()
        .ok_or_else(|| AppError::BadRequest("論文がありません".into()))?;
    let (Some(key), Some(((had, had_origin), old_tags, old_note)), true) = (key, before, item.ok)
    else {
        return Ok(item);
    };
    let added_tags: Vec<String> = tags_of(pool, user_id, &key)
        .await?
        .into_iter()
        .filter(|t| !old_tags.contains(t))
        .collect();
    let added_note = match old_note {
        Some(_) => String::new(),
        None => note_of(pool, user_id, &key).await?.unwrap_or_default(),
    };
    let tags_json = serde_json::to_string(&added_tags).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO research_items (research_id, user_id, seq, item_key, title, decision, reason,
             added_library, added_origin, added_tags, added_note)
         VALUES (?1, ?2, (SELECT COALESCE(MAX(seq) + 1, 0) FROM research_items WHERE research_id = ?1), ?3, ?4, 'adopted', ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(id)
    .bind(user_id)
    .bind(&key)
    .bind(clean_text(&item.title, MAX_TITLE_CHARS))
    .bind(clean_text(&req.reason, MAX_REASON_CHARS))
    .bind(!had)
    .bind(!had_origin)
    .bind(tags_json)
    .bind(added_note)
    .execute(pool)
    .await?;
    Ok(item)
}

/// 作った系統図を調査に付ける。
pub async fn attach_lineage(
    pool: &SqlitePool,
    user_id: i64,
    id: i64,
    lineage_id: i64,
) -> AppResult<()> {
    sqlx::query("UPDATE researches SET lineage_id = ? WHERE id = ? AND user_id = ?")
        .bind(lineage_id)
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}

type AddedRow = (String, bool, bool, String, String);

/// 取り込みを元に戻す（この調査で作った系統図も消す）。
pub async fn undo(pool: &SqlitePool, user_id: i64, id: i64) -> AppResult<UndoResult> {
    open_research(pool, user_id, id).await?;
    let mut tx = pool.begin().await?;
    // 同時に 2 回押されても、1 回だけ戻す
    let lineage: Option<i64> = sqlx::query_scalar(
        "UPDATE researches SET undone_at = ? WHERE id = ? AND user_id = ? AND undone_at = 0 RETURNING lineage_id",
    )
    .bind(now_secs())
    .bind(id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let lineage = lineage.ok_or_else(missing)?;
    let rows: Vec<AddedRow> = sqlx::query_as(
        "SELECT item_key, added_library, added_origin, added_tags, added_note FROM research_items
         WHERE research_id = ? AND decision = 'adopted'",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let mut out = UndoResult::default();
    for (key, added, origin, tags, note) in rows {
        let added_tags: Vec<String> = serde_json::from_str(&tags).unwrap_or_default();
        let now_tags: Vec<String> =
            sqlx::query_scalar("SELECT tag FROM paper_tags WHERE user_id = ? AND item_key = ?")
                .bind(user_id)
                .bind(&key)
                .fetch_all(&mut *tx)
                .await?;
        let now_note: Option<String> =
            sqlx::query_scalar("SELECT body FROM paper_notes WHERE user_id = ? AND item_key = ?")
                .bind(user_id)
                .bind(&key)
                .fetch_optional(&mut *tx)
                .await?;
        let touched = now_tags.iter().any(|t| !added_tags.contains(t))
            || now_note.as_deref().unwrap_or("") != note;
        if added && touched {
            // 取り込んだあとで利用者が手を入れたものは、そのまま残す
            out.kept += 1;
            continue;
        }
        for t in &added_tags {
            sqlx::query("DELETE FROM paper_tags WHERE user_id = ? AND item_key = ? AND tag = ?")
                .bind(user_id)
                .bind(&key)
                .bind(t)
                .execute(&mut *tx)
                .await?;
        }
        if !note.is_empty() {
            sqlx::query("DELETE FROM paper_notes WHERE user_id = ? AND item_key = ? AND body = ?")
                .bind(user_id)
                .bind(&key)
                .bind(&note)
                .execute(&mut *tx)
                .await?;
        }
        if origin {
            sqlx::query(
                "DELETE FROM paper_origins WHERE user_id = ?1 AND item_key = ?2
                   AND (ai, purpose) = (SELECT ai, purpose FROM researches WHERE id = ?3)",
            )
            .bind(user_id)
            .bind(&key)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        if added {
            sqlx::query("DELETE FROM my_library WHERE user_id = ? AND paper_id = ?")
                .bind(user_id)
                .bind(&key)
                .execute(&mut *tx)
                .await?;
            out.removed += 1;
        } else {
            out.kept += 1;
        }
    }
    tx.commit().await?;
    if lineage > 0 {
        match crate::lineage::delete_chart(pool, user_id, lineage).await {
            // 利用者が先に消していたら、それでよい
            Ok(()) | Err(AppError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

type Row = (i64, String, String, String, i64, i64, i64, Option<String>);
type ItemRow = (i64, String, String, String, String, String);

/// 自分の調査（新しい順）。`id` があればその 1 つ。
async fn load(pool: &SqlitePool, user_id: i64, id: Option<i64>) -> sqlx::Result<Vec<Research>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.id, r.ai, r.purpose, r.summary, r.created_at, r.undone_at, r.lineage_id,
                (SELECT title FROM lineage_charts c WHERE c.id = r.lineage_id AND c.owner_id = r.user_id)
         FROM researches r WHERE r.user_id = ?1 AND (?2 IS NULL OR r.id = ?2) ORDER BY r.id DESC",
    )
    .bind(user_id)
    .bind(id)
    .fetch_all(pool)
    .await?;
    let items: Vec<ItemRow> = sqlx::query_as(
        "SELECT research_id, item_key, title, decision, reason, ai_reason FROM research_items
         WHERE user_id = ?1 AND (?2 IS NULL OR research_id = ?2)
         ORDER BY research_id, decision <> 'adopted', seq",
    )
    .bind(user_id)
    .bind(id)
    .fetch_all(pool)
    .await?;
    let mut by: HashMap<i64, Vec<ResearchItem>> = HashMap::new();
    for (rid, key, title, decision, reason, ai_reason) in items {
        by.entry(rid).or_default().push(ResearchItem {
            key,
            title,
            decision: Decision::parse(&decision).unwrap_or_default(),
            reason,
            ai_reason,
        });
    }
    Ok(rows
        .into_iter()
        .map(
            |(id, ai, purpose, summary, created_at, undone_at, lineage_id, title)| Research {
                id,
                ai,
                purpose,
                summary,
                created_at,
                undone_at,
                lineage: title.map(|t| (lineage_id, t)),
                items: by.remove(&id).unwrap_or_default(),
            },
        )
        .collect())
}

#[cfg(test)]
pub async fn get(pool: &SqlitePool, user_id: i64, id: i64) -> AppResult<Research> {
    load(pool, user_id, Some(id))
        .await?
        .into_iter()
        .next()
        .ok_or_else(missing)
}

/// 前に見送った論文。
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Skipped {
    pub key: String,
    pub title: String,
    pub reason: String,
    /// 見送ったのが利用者か（false ならエージェント）
    pub by_user: bool,
}

/// この調査の候補のうち、前から持っていて、そのことをエージェントに伝えてよい論文（社外秘のものは除く）。
async fn owned_to_tell(pool: &SqlitePool, user_id: i64, id: i64) -> sqlx::Result<Vec<String>> {
    let hidden = crate::agent::hidden(pool, user_id).await?;
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT item_key FROM research_items WHERE research_id = ? AND user_id = ? AND decision = 'owned' ORDER BY seq",
    )
    .bind(id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(keys.into_iter().filter(|k| !hidden.contains(k)).collect())
}

/// 前に見送った論文と理由（同じ論文を何度も勧められないように）。新しい判断を先に。
pub async fn skipped_before(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<Skipped>> {
    sqlx::query_as(
        "SELECT item_key AS key, title, reason, decision = 'skipped_by_user' AS by_user FROM research_items
         WHERE user_id = ? AND decision IN ('skipped_by_ai', 'skipped_by_user') ORDER BY research_id DESC, seq",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ───────────── ハンドラ ─────────────

/// `GET /api/agent/research`
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<ResearchList>> {
    Ok(Json(ResearchList {
        items: load(&state.db, user.id, None).await?,
    }))
}

/// `POST /api/agent/research` → 作った調査の番号と、前から持っている候補
pub async fn post_start(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<ResearchStart>, JsonRejection>,
) -> AppResult<Json<ResearchStarted>> {
    let req = json_body(body)?;
    crate::audit::note(format!(
        "{} / 調査を始める「{}」",
        agent_name(&req.ai),
        req.purpose
    ));
    crate::agent::require(
        &state,
        user.id,
        paper_reader_shared::ai_import::WEBMCP_IMPORT_TOOL,
    )
    .await?;
    let id = start(&state.db, user.id, &req).await?;
    Ok(Json(ResearchStarted {
        id,
        owned: owned_to_tell(&state.db, user.id, id).await?,
    }))
}

/// `POST /api/agent/research/{id}/paper` — 1 件取り込む。
pub async fn post_paper(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<ResearchPaper>, JsonRejection>,
) -> AppResult<Json<ImportItemResult>> {
    let req = json_body(body)?;
    crate::audit::note(format!("調査 {id} / 論文を取り込む: {}", req.paper.title));
    crate::agent::require(
        &state,
        user.id,
        paper_reader_shared::ai_import::WEBMCP_IMPORT_TOOL,
    )
    .await?;
    Ok(Json(add_paper(&state.db, user.id, id, &req).await?))
}

/// `POST /api/agent/research/{id}/undo` — 利用者が画面から元に戻す（一時停止中でも使える）。
pub async fn post_undo(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<UndoResult>> {
    let r = undo(&state.db, user.id, id).await?;
    crate::audit::note(format!(
        "調査 {id} の取り込みを元に戻す（{} 件）",
        r.removed
    ));
    Ok(Json(r))
}

/// `DELETE /api/agent/research/{id}` — 記録だけを消す（取り込んだ論文は残る）。
pub async fn delete_one(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let n = sqlx::query("DELETE FROM researches WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(missing());
    }
    sqlx::query("DELETE FROM research_items WHERE research_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::agent::{Decision, SkippedPaper};
    use paper_reader_shared::ai_import::ImportPaper;

    async fn pool() -> SqlitePool {
        crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await
    }

    fn begin() -> ResearchStart {
        ResearchStart {
            ai: "Claude".into(),
            purpose: "固体電解質".into(),
            summary: "まとめ".into(),
            skipped: vec![SkippedPaper {
                id: "2301.00009".into(),
                title: "Old".into(),
                reason: "古い".into(),
                by_user: true,
                ..Default::default()
            }],
        }
    }

    fn paper(id: &str) -> ResearchPaper {
        ResearchPaper {
            paper: ImportPaper {
                id: id.into(),
                title: format!("T {id}"),
                tags: vec!["電池".into()],
                note: "要点".into(),
                ..Default::default()
            },
            reason: "新しい".into(),
        }
    }

    async fn library(pool: &SqlitePool) -> Vec<String> {
        crate::my_library::list_items(pool, 1)
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.paper_id)
            .collect()
    }

    async fn count(pool: &SqlitePool, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn records_adopted_and_skipped_papers() {
        let pool = pool().await;
        let id = start(&pool, 1, &begin()).await.unwrap();
        let r = add_paper(&pool, 1, id, &paper("2301.00001v2"))
            .await
            .unwrap();
        assert!(r.ok, "{}", r.message);
        let bad = add_paper(&pool, 1, id, &paper("../etc")).await.unwrap();
        assert!(!bad.ok);
        let got = get(&pool, 1, id).await.unwrap();
        let d: Vec<_> = got
            .items
            .iter()
            .map(|i| (i.decision, i.key.as_str()))
            .collect();
        assert_eq!(
            d,
            [
                (Decision::Adopted, "2301.00001"),
                (Decision::SkippedByUser, "2301.00009")
            ]
        );
        assert_eq!(got.items[0].reason, "新しい");
        // ほかの人の調査は、読むことも足すこともできない
        assert!(get(&pool, 2, id).await.is_err());
        assert!(add_paper(&pool, 2, id, &paper("2301.00002")).await.is_err());
        assert!(undo(&pool, 2, id).await.is_err());
    }

    #[tokio::test]
    async fn papers_the_user_already_has_are_not_counted_as_skipped() {
        let pool = pool().await;
        for id in ["2301.00001", "2301.00002"] {
            crate::my_library::put_item(&pool, 1, id, "mine", &[], 100)
                .await
                .unwrap();
        }
        crate::secrecy::set(
            &pool,
            1,
            "2301.00002",
            Some(paper_reader_shared::governance::Secrecy::Confidential),
        )
        .await
        .unwrap();
        let left = |id: &str| SkippedPaper {
            id: id.into(),
            title: id.into(),
            ai_reason: "原典".into(),
            by_user: true,
            ..Default::default()
        };
        let req = ResearchStart {
            skipped: vec![
                left("2301.00001v3"),
                left("2301.00002"),
                left("2301.00003v1"),
            ],
            ..begin()
        };
        let id = start(&pool, 1, &req).await.unwrap();
        let got = get(&pool, 1, id).await.unwrap();
        let d: Vec<_> = got.items.iter().map(|i| i.decision).collect();
        assert_eq!(
            d,
            [Decision::Owned, Decision::Owned, Decision::SkippedByUser]
        );
        assert_eq!(got.items[2].ai_reason, "原典");
        // 前に見送ったのは 1 件だけ（版の番号は付けずに残す）
        let old = skipped_before(&pool, 1).await.unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!((old[0].key.as_str(), old[0].by_user), ("2301.00003", true));
        // 社外秘のものは、持っていることも AI に知らせない
        assert_eq!(owned_to_tell(&pool, 1, id).await.unwrap(), ["2301.00001"]);
    }

    #[tokio::test]
    async fn undo_removes_only_what_the_import_added() {
        let pool = pool().await;
        // 前からあった論文（タグとメモつき）
        crate::my_library::put_item(&pool, 1, "2301.00002", "mine", &[], 100)
            .await
            .unwrap();
        crate::my_library::set_tags(&pool, 1, "2301.00002", &["前から".into()], 100)
            .await
            .unwrap();
        crate::notes::upsert(&pool, 1, "2301.00002", "自分のメモ", false, 1)
            .await
            .unwrap();
        let id = start(&pool, 1, &begin()).await.unwrap();
        for p in ["2301.00001", "2301.00002"] {
            assert!(add_paper(&pool, 1, id, &paper(p)).await.unwrap().ok);
        }
        let r = undo(&pool, 1, id).await.unwrap();
        assert_eq!((r.removed, r.kept), (1, 1));
        assert_eq!(library(&pool).await, ["2301.00002"]);
        assert_eq!(count(&pool, "paper_tags").await, 1);
        assert_eq!(count(&pool, "paper_notes").await, 1);
        assert_eq!(count(&pool, "paper_origins").await, 0);
        // 記録は残る。2 回は戻せない
        assert!(get(&pool, 1, id).await.unwrap().undone_at > 0);
        assert!(undo(&pool, 1, id).await.is_err());
        assert!(add_paper(&pool, 1, id, &paper("2301.00003")).await.is_err());
    }

    #[tokio::test]
    async fn undo_keeps_what_the_user_changed_afterwards() {
        let pool = pool().await;
        let id = start(&pool, 1, &begin()).await.unwrap();
        add_paper(&pool, 1, id, &paper("2301.00001")).await.unwrap();
        crate::notes::upsert(&pool, 1, "2301.00001", "書き直したメモ", false, 9)
            .await
            .unwrap();
        let r = undo(&pool, 1, id).await.unwrap();
        assert_eq!((r.removed, r.kept), (0, 1));
        assert_eq!(library(&pool).await, ["2301.00001"]);
        assert_eq!(count(&pool, "paper_notes").await, 1);
    }
}
