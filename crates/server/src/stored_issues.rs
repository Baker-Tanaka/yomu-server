//! Issue をこのサーバーの DB に保存する（#80）: 設定（管理者）・保存・一覧・削除と、QR で運んできた Issue を送り先に送る。
//!
//! - 既定は保存しない（これまでどおり送り先の GitHub・GitLab に直接作る）。管理者が ⚙ で「DB に保存」を選んだときだけ、
//!   `POST /api/feedback` は送り先ではなくこの DB に保存する
//! - 一覧はログインしている人なら誰でも見られる（Issue は送り先に出すためのもの）。消せるのは書いた本人と管理者
//! - `POST /api/issues/import` は、別のサーバーで保存して QR で運んできた Issue を、押した利用者のアカウントで送り先に作る

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use paper_reader_shared::issue::{
    IssueCreated, StoredIssue, StoredIssueQuery, StoredIssuesResponse,
};
use paper_reader_shared::issue_qr::{IssuePacket, validate_packet};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};

/// 保存しておける Issue の数（全員の合計）
pub const MAX_STORED_ISSUES: usize = 1_000;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// DB に保存する設定か。
pub async fn store_db(pool: &SqlitePool) -> sqlx::Result<bool> {
    let on: Option<i64> = sqlx::query_scalar("SELECT store_db FROM issue_store WHERE id = 1")
        .fetch_optional(pool)
        .await?;
    Ok(on.unwrap_or(0) != 0)
}

/// DB に保存するかを設定する。
pub async fn set_store_db(pool: &SqlitePool, on: bool) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO issue_store (id, store_db, updated_at) VALUES (1, ?, ?)
         ON CONFLICT(id) DO UPDATE SET store_db = excluded.store_db, updated_at = excluded.updated_at",
    )
    .bind(i64::from(on))
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

/// 保存する。いっぱい（`max` 件）なら None。
pub async fn insert(
    pool: &SqlitePool,
    user_id: i64,
    title: &str,
    body: &str,
    labels: &[String],
    max: usize,
) -> sqlx::Result<Option<i64>> {
    // 数えると書くを 1 つのトランザクションで（同時の保存で上限を超えないように）
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM stored_issues")
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= max {
        return Ok(None);
    }
    let labels = serde_json::to_string(labels).unwrap_or_else(|_| "[]".into());
    let id = sqlx::query(
        "INSERT INTO stored_issues (user_id, title, body, labels, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(title)
    .bind(body)
    .bind(labels)
    .bind(now_secs())
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    tx.commit().await?;
    Ok(Some(id))
}

/// 一覧の 1 行（id, 書いた人, 題名, 本文, ラベルの JSON, 時刻, 書いた人の名前）
type Row = (i64, i64, String, String, String, i64, Option<String>);

/// 新しい順の一覧（`viewer` が書いたものは mine）。
pub async fn list(pool: &SqlitePool, viewer: i64) -> sqlx::Result<Vec<StoredIssue>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT s.id, s.user_id, s.title, s.body, s.labels, s.created_at, u.name
         FROM stored_issues s LEFT JOIN users u ON u.id = s.user_id
         ORDER BY s.created_at DESC, s.id DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, user_id, title, body, labels, created_at, name)| StoredIssue {
                id,
                title,
                body,
                labels: serde_json::from_str(&labels).unwrap_or_default(),
                author: name.unwrap_or_else(|| "（消した利用者）".into()),
                created_at,
                mine: user_id == viewer,
            },
        )
        .collect())
}

/// 消す（書いた本人か管理者だけ）。消したら true。
pub async fn delete(pool: &SqlitePool, id: i64, user_id: i64, admin: bool) -> sqlx::Result<bool> {
    let done = sqlx::query("DELETE FROM stored_issues WHERE id = ? AND (user_id = ? OR ?)")
        .bind(id)
        .bind(user_id)
        .bind(admin)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// 運んできた Issue の本文（どこから来たかを最後に書き添える）。
fn imported_body(p: &IssuePacket) -> String {
    format!(
        "{}\n\n---\n（別の Yomu サーバーで保存し、QR コードで運んで送った Issue）\n",
        p.body.trim_end()
    )
}

// ───────────── ハンドラ ─────────────

async fn response(pool: &SqlitePool, viewer: i64) -> AppResult<Json<StoredIssuesResponse>> {
    Ok(Json(StoredIssuesResponse {
        items: list(pool, viewer).await?,
        store_db: store_db(pool).await?,
    }))
}

/// `GET /api/stored-issues` — 保存した Issue の一覧（ログインしていれば誰でも）。
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<StoredIssuesResponse>> {
    response(&state.db, user.id).await
}

/// `DELETE /api/stored-issues?id=` — 消す（書いた本人か管理者だけ）。
pub async fn delete_one(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<StoredIssueQuery>, QueryRejection>,
) -> AppResult<Json<StoredIssuesResponse>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("id を指定してください".into()))?;
    if !delete(&state.db, q.id, user.id, user.admin).await? {
        return Err(AppError::Forbidden(
            "消せるのは自分が書いた Issue だけです（Webアプリのアドミンはすべて消せます）".into(),
        ));
    }
    response(&state.db, user.id).await
}

/// `POST /api/issues/import` — QR で運んできた Issue を、押した利用者のアカウントで送り先に作る。
pub async fn post_import(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<IssuePacket>, JsonRejection>,
) -> AppResult<Json<IssueCreated>> {
    let Json(p) =
        body.map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))?;
    validate_packet(&p).map_err(AppError::BadRequest)?;
    crate::feedback::check_interval(&state.feedback, user.id).await?;
    let labels = crate::feedback::sanitize_labels(&p.labels);
    let body = imported_body(&p);
    let issue = crate::issues::NewIssue {
        title: p.title.trim(),
        body: &body,
        labels: &labels,
    };
    let created = crate::issues::create_issue(&state, user.id, &issue).await?;
    // 作れたときだけ数える（フィードバックと同じ間隔の決まり）
    state
        .feedback
        .last_submit
        .lock()
        .await
        .insert(user.id, std::time::Instant::now());
    tracing::info!(
        user = user.id,
        number = created.number,
        "imported issue sent"
    );
    Ok(Json(created))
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
        for (id, name) in [(1, "alice"), (2, "bob")] {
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

    fn l(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[tokio::test]
    async fn store_setting_defaults_off_and_can_be_switched() {
        let pool = pool().await;
        assert!(!store_db(&pool).await.unwrap(), "既定は保存しない");
        set_store_db(&pool, true).await.unwrap();
        assert!(store_db(&pool).await.unwrap());
        set_store_db(&pool, false).await.unwrap();
        assert!(!store_db(&pool).await.unwrap());
    }

    #[tokio::test]
    async fn issues_are_listed_newest_first_with_author_and_labels() {
        let pool = pool().await;
        let a = insert(&pool, 1, "A", "本文 A", &l(&["bug"]), 10)
            .await
            .unwrap()
            .unwrap();
        let b = insert(&pool, 2, "B", "本文 B", &[], 10)
            .await
            .unwrap()
            .unwrap();
        assert!(b > a);
        let items = list(&pool, 1).await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            (
                items[0].id,
                items[0].title.as_str(),
                items[0].author.as_str()
            ),
            (b, "B", "bob")
        );
        assert!(!items[0].mine);
        assert_eq!(items[1].labels, l(&["bug"]));
        assert!(items[1].mine);
        assert_eq!(items[1].body, "本文 A");
    }

    #[tokio::test]
    async fn insert_stops_at_the_limit() {
        let pool = pool().await;
        assert!(insert(&pool, 1, "A", "x", &[], 2).await.unwrap().is_some());
        assert!(insert(&pool, 1, "B", "x", &[], 2).await.unwrap().is_some());
        assert!(insert(&pool, 1, "C", "x", &[], 2).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn only_the_author_or_an_admin_can_delete() {
        let pool = pool().await;
        let id = insert(&pool, 1, "A", "x", &[], 10).await.unwrap().unwrap();
        assert!(
            !delete(&pool, id, 2, false).await.unwrap(),
            "ほかの人は消せない"
        );
        assert_eq!(list(&pool, 1).await.unwrap().len(), 1);
        assert!(delete(&pool, id, 1, false).await.unwrap());
        let id = insert(&pool, 1, "B", "x", &[], 10).await.unwrap().unwrap();
        assert!(
            delete(&pool, id, 2, true).await.unwrap(),
            "Webアプリのアドミンは消せる"
        );
        assert!(list(&pool, 1).await.unwrap().is_empty());
    }

    #[test]
    fn imported_body_notes_where_it_came_from() {
        let p = IssuePacket {
            title: "T".into(),
            body: "本文".into(),
            labels: vec![],
        };
        let b = imported_body(&p);
        assert!(b.starts_with("本文"));
        assert!(b.contains("QR"));
    }
}
