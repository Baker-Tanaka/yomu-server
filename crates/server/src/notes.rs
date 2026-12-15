//! 論文のメモ（#84）: `GET /api/notes?key=`、`PUT /api/notes`。
//!
//! - 自分のメモは論文ごとに 1 つ。本文を空にして送ると消す
//! - 共有したメモは、ログインしている全員が同じ論文のメモの欄で読める（書き換え・消すのは本人だけ）
//! - 鍵はタグと同じ形（[`crate::my_library::valid_tag_key`]）

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use paper_reader_shared::note::{
    MAX_NOTES, MAX_SHARED_NOTES, NotePut, NotesQuery, NotesResponse, PaperNote, normalize_note,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};
use crate::my_library::valid_tag_key;

/// `GET /api/notes?key=`
pub async fn get_notes(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<NotesQuery>, QueryRejection>,
) -> AppResult<Json<NotesResponse>> {
    let Query(q) = query.map_err(|e| AppError::BadRequest(format!("クエリが不正です: {e}")))?;
    let key = valid_tag_key(&q.key).map_err(AppError::BadRequest)?;
    Ok(Json(notes_for(&state.db, user.id, &key).await?))
}

/// `PUT /api/notes` — 自分のメモを書く（本文が空なら消す）。
pub async fn put_note(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<NotePut>, JsonRejection>,
) -> AppResult<Json<NotesResponse>> {
    let Json(req) =
        body.map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    let text = normalize_note(&req.body).map_err(AppError::BadRequest)?;
    if text.is_empty() {
        delete(&state.db, user.id, &key).await?;
    } else if !upsert(&state.db, user.id, &key, &text, req.shared, now_secs()).await? {
        return Err(AppError::BadRequest(format!(
            "メモは {MAX_NOTES} 件までです。使わないメモを消してください"
        )));
    }
    Ok(Json(notes_for(&state.db, user.id, &key).await?))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ───────────── DB ─────────────

type NoteRow = (String, String, bool, i64);

/// 自分のメモと、ほかの人が共有したメモ（新しい順）。
async fn notes_for(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<NotesResponse> {
    let mine: Option<NoteRow> = sqlx::query_as(
        "SELECT u.name, n.body, n.shared <> 0, n.updated_at FROM paper_notes n
         JOIN users u ON u.id = n.user_id WHERE n.user_id = ? AND n.item_key = ?",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    let shared: Vec<NoteRow> = sqlx::query_as(
        "SELECT u.name, n.body, n.shared <> 0, n.updated_at FROM paper_notes n
         JOIN users u ON u.id = n.user_id
         WHERE n.item_key = ? AND n.shared <> 0 AND n.user_id <> ?
         ORDER BY n.updated_at DESC, n.user_id LIMIT ?",
    )
    .bind(key)
    .bind(user_id)
    .bind(MAX_SHARED_NOTES as i64)
    .fetch_all(pool)
    .await?;
    let note = |(author, body, shared, updated_at): NoteRow| PaperNote {
        author,
        body,
        shared,
        updated_at,
    };
    Ok(NotesResponse {
        key: key.to_string(),
        mine: mine.map(note),
        shared: shared.into_iter().map(note).collect(),
    })
}

/// 書く。上限に達していて新しく書けないときは false。
pub(crate) async fn upsert(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    body: &str,
    shared: bool,
    now: i64,
) -> sqlx::Result<bool> {
    // 新しく書くときだけ上限を確かめる（書き換えはいつでもできる）。同じ利用者の要求は同時には少ないので、
    // 数えてから書くあいだに増えても上限をわずかに超えるだけ
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM paper_notes WHERE user_id = ? AND item_key = ?")
            .bind(user_id)
            .bind(key)
            .fetch_optional(pool)
            .await?;
    if exists.is_none() {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_notes WHERE user_id = ?")
            .bind(user_id)
            .fetch_one(pool)
            .await?;
        if count >= MAX_NOTES as i64 {
            return Ok(false);
        }
    }
    sqlx::query(
        "INSERT INTO paper_notes (user_id, item_key, body, shared, updated_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (user_id, item_key) DO UPDATE SET
           body = excluded.body, shared = excluded.shared, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(key)
    .bind(body)
    .bind(shared)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(true)
}

async fn delete(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM paper_notes WHERE user_id = ? AND item_key = ?")
        .bind(user_id)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for (id, name) in [(1, "alice"), (2, "bob"), (3, "carol")] {
            sqlx::query(
                "INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (?, ?, 'x', 0, 0)",
            )
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool
    }

    const KEY: &str = "1706.03762";

    #[tokio::test]
    async fn own_note_is_returned_as_mine() {
        let pool = pool().await;
        assert!(upsert(&pool, 1, KEY, "メモ", false, 10).await.unwrap());
        let r = notes_for(&pool, 1, KEY).await.unwrap();
        let mine = r.mine.unwrap();
        assert_eq!(mine.body, "メモ");
        assert_eq!(mine.author, "alice");
        assert!(!mine.shared);
        assert!(r.shared.is_empty());
        assert_eq!(r.key, KEY);
    }

    #[tokio::test]
    async fn private_notes_are_hidden_from_others() {
        let pool = pool().await;
        upsert(&pool, 1, KEY, "ひみつ", false, 10).await.unwrap();
        let r = notes_for(&pool, 2, KEY).await.unwrap();
        assert!(r.mine.is_none());
        assert!(r.shared.is_empty());
    }

    #[tokio::test]
    async fn shared_notes_are_visible_to_others_newest_first() {
        let pool = pool().await;
        upsert(&pool, 1, KEY, "alice の共有", true, 10)
            .await
            .unwrap();
        upsert(&pool, 3, KEY, "carol の共有", true, 20)
            .await
            .unwrap();
        upsert(&pool, 3, "2005.14165", "別の論文", true, 30)
            .await
            .unwrap();
        let r = notes_for(&pool, 2, KEY).await.unwrap();
        let authors: Vec<&str> = r.shared.iter().map(|n| n.author.as_str()).collect();
        assert_eq!(authors, vec!["carol", "alice"]);
        // 自分の共有したメモは shared には入れない（mine に出す）
        let r = notes_for(&pool, 1, KEY).await.unwrap();
        assert!(r.mine.unwrap().shared);
        assert_eq!(r.shared.len(), 1);
    }

    #[tokio::test]
    async fn unsharing_hides_the_note_again() {
        let pool = pool().await;
        upsert(&pool, 1, KEY, "a", true, 10).await.unwrap();
        upsert(&pool, 1, KEY, "a2", false, 11).await.unwrap();
        assert!(notes_for(&pool, 2, KEY).await.unwrap().shared.is_empty());
        assert_eq!(
            notes_for(&pool, 1, KEY).await.unwrap().mine.unwrap().body,
            "a2"
        );
    }

    #[tokio::test]
    async fn delete_removes_only_own_note() {
        let pool = pool().await;
        upsert(&pool, 1, KEY, "a", true, 10).await.unwrap();
        upsert(&pool, 2, KEY, "b", true, 10).await.unwrap();
        delete(&pool, 2, KEY).await.unwrap();
        let r = notes_for(&pool, 2, KEY).await.unwrap();
        assert!(r.mine.is_none());
        assert_eq!(r.shared.len(), 1);
    }

    #[tokio::test]
    async fn limit_blocks_new_notes_but_allows_rewrites() {
        let pool = pool().await;
        for i in 0..MAX_NOTES {
            sqlx::query(
                "INSERT INTO paper_notes (user_id, item_key, body, shared, updated_at) VALUES (1, ?, 'x', 0, 0)",
            )
            .bind(format!("k{i}"))
            .execute(&pool)
            .await
            .unwrap();
        }
        assert!(!upsert(&pool, 1, KEY, "new", false, 1).await.unwrap());
        assert!(upsert(&pool, 1, "k0", "rewrite", false, 1).await.unwrap());
        // ほかの人には関係しない
        assert!(upsert(&pool, 2, KEY, "bob", false, 1).await.unwrap());
    }

    #[tokio::test]
    async fn shared_list_is_capped() {
        let pool = pool().await;
        for i in 0..(MAX_SHARED_NOTES as i64 + 5) {
            sqlx::query(
                "INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (?, ?, 'x', 0, 0)",
            )
            .bind(100 + i)
            .bind(format!("u{i}"))
            .execute(&pool)
            .await
            .unwrap();
            upsert(&pool, 100 + i, KEY, "x", true, i).await.unwrap();
        }
        let r = notes_for(&pool, 1, KEY).await.unwrap();
        assert_eq!(r.shared.len(), MAX_SHARED_NOTES);
    }
}
