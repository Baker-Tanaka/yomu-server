//! 情報の区分（`/api/secrecy`）と、共有のしかたの決まり（`/api/share-policy`・`/api/groups/{id}/policy`）。
//!
//! - 区分は利用者ごとに論文・PDF へ付ける。PDF は同じ中身を持つ人の中でいちばん厳しい区分が全員に効く
//! - 厳しくしたら、その区分では許されない自分の公開・メモの共有を取り消す

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use paper_reader_shared::governance::{
    Secrecy, SecrecyPut, SecrecyQuery, SecrecyState, SharePolicy, check_note_share, check_share,
};
use paper_reader_shared::group::GroupsResponse;
use sqlx::SqlitePool;

use crate::AppState;
use crate::app_settings;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::my_library::valid_tag_key;

const POLICY_KEY: &str = "share_policy";

/// 効いている区分。
pub async fn effective<'e>(
    db: impl sqlx::SqliteExecutor<'e>,
    user_id: i64,
    key: &str,
) -> sqlx::Result<Option<Secrecy>> {
    let level: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(level) FROM paper_secrecy WHERE item_key = ?1 AND (user_id = ?2 OR ?1 LIKE 'pdf:%')",
    )
    .bind(key)
    .bind(user_id)
    .fetch_one(db)
    .await?;
    Ok(level.and_then(Secrecy::from_level))
}

/// 自分の論文・PDF に効いている区分の一覧。
pub async fn list_for(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<(String, Secrecy)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT item_key, MAX(level) FROM paper_secrecy
         WHERE user_id = ?1 OR item_key IN (SELECT 'pdf:' || sha256 FROM pdf_docs WHERE user_id = ?1)
         GROUP BY item_key",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (key, level) in rows {
        // 論文は自分の区分だけ、PDF は持っている人の中でいちばん厳しいもの
        let level = if key.starts_with("pdf:") {
            // 自分の PDF になくなっていても、付けた区分は残る
            effective(pool, user_id, &key).await?
        } else {
            Secrecy::from_level(level)
        };
        if let Some(l) = level {
            out.push((key, l));
        }
    }
    Ok(out)
}

async fn state_of(
    db: &mut sqlx::SqliteConnection,
    user_id: i64,
    key: &str,
) -> sqlx::Result<SecrecyState> {
    let mine: Option<i64> =
        sqlx::query_scalar("SELECT level FROM paper_secrecy WHERE user_id = ? AND item_key = ?")
            .bind(user_id)
            .bind(key)
            .fetch_optional(&mut *db)
            .await?;
    Ok(SecrecyState {
        key: key.to_string(),
        mine: mine.and_then(Secrecy::from_level),
        effective: effective(&mut *db, user_id, key).await?,
        revoked: 0,
    })
}

/// 区分を付ける・外す。許されなくなった自分の公開とメモの共有を取り消す。
pub async fn set(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    level: Option<Secrecy>,
) -> AppResult<SecrecyState> {
    let mut tx = pool.begin().await?;
    match level {
        Some(l) => {
            sqlx::query(
                "INSERT INTO paper_secrecy (user_id, item_key, level, updated_at) VALUES (?, ?, ?, ?)
                 ON CONFLICT(user_id, item_key) DO UPDATE SET level = excluded.level, updated_at = excluded.updated_at",
            )
            .bind(user_id)
            .bind(key)
            .bind(l.level())
            .bind(now_secs())
            .execute(&mut *tx)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM paper_secrecy WHERE user_id = ? AND item_key = ?")
                .bind(user_id)
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
    }
    let mut state = state_of(&mut tx, user_id, key).await?;
    let (kind, ref_id) = match key.strip_prefix("pdf:") {
        Some(sha) => ("pdf", sha),
        None => ("paper", key),
    };
    let shares: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT s.id, s.listed, EXISTS (SELECT 1 FROM share_groups g WHERE g.share_id = s.id)
         FROM shares s WHERE s.owner_id = ? AND s.kind = ? AND s.ref_id = ? AND s.revoked_at IS NULL",
    )
    .bind(user_id)
    .bind(kind)
    .bind(ref_id)
    .fetch_all(&mut *tx)
    .await?;
    for (id, listed, scoped) in shares {
        if check_share(state.effective, listed, scoped).is_err() {
            sqlx::query("UPDATE shares SET revoked_at = ?, revoked_by = ? WHERE id = ?")
                .bind(now_secs())
                .bind(user_id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            state.revoked += 1;
        }
    }
    if check_note_share(state.effective).is_err() {
        state.revoked += sqlx::query(
            "UPDATE paper_notes SET shared = 0 WHERE user_id = ? AND item_key = ? AND shared <> 0",
        )
        .bind(user_id)
        .bind(key)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    tx.commit().await?;
    Ok(state)
}

/// `GET /api/secrecy?key=`
pub async fn get_secrecy(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<SecrecyQuery>, QueryRejection>,
) -> AppResult<Json<SecrecyState>> {
    let Query(q) = query.map_err(|e| AppError::BadRequest(format!("クエリが不正です: {e}")))?;
    let key = valid_tag_key(&q.key).map_err(AppError::BadRequest)?;
    let mut conn = state.db.acquire().await?;
    Ok(Json(state_of(&mut conn, user.id, &key).await?))
}

/// `PUT /api/secrecy`
pub async fn put_secrecy(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<SecrecyPut>, JsonRejection>,
) -> AppResult<Json<SecrecyState>> {
    let req = json_body(body)?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    crate::audit::note(format!(
        "区分: {}（{key}）",
        req.level.map_or("なし", Secrecy::label)
    ));
    Ok(Json(set(&state.db, user.id, &key, req.level).await?))
}

/// 全員に公開するとき・リンクだけの共有の決まり。
pub async fn everyone_policy(pool: &SqlitePool) -> sqlx::Result<SharePolicy> {
    app_settings::load(pool, POLICY_KEY).await
}

/// 選んだ範囲の決まり（グループが複数なら厳しいほう）。
pub async fn policy_for(pool: &SqlitePool, groups: &[i64]) -> sqlx::Result<SharePolicy> {
    if groups.is_empty() {
        return everyone_policy(pool).await;
    }
    let mut out = SharePolicy::default();
    for g in groups {
        let row: Option<(bool, i64)> =
            sqlx::query_as("SELECT meta_only, max_days FROM groups WHERE id = ?")
                .bind(g)
                .fetch_optional(pool)
                .await?;
        if let Some((meta_only, max_days)) = row {
            out = out.stricter(SharePolicy {
                meta_only,
                max_days,
            });
        }
    }
    Ok(out)
}

/// `PUT /api/share-policy` — 全員への公開・リンクだけの共有の決まり（Web アプリのアドミンだけ）。
pub async fn put_everyone(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<SharePolicy>, JsonRejection>,
) -> AppResult<Json<GroupsResponse>> {
    user.require_admin()?;
    let p = json_body(body)?.normalized();
    app_settings::save(&state.db, POLICY_KEY, &p).await?;
    crate::audit::note(format!("全員への共有の決まり: {}", describe(p)));
    Ok(Json(crate::groups::list_for(&state.db, &user).await?))
}

/// `PUT /api/groups/{id}/policy` — グループの決まり（グループの管理者か Web アプリのアドミン）。
pub async fn put_group(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<SharePolicy>, JsonRejection>,
) -> AppResult<Json<GroupsResponse>> {
    crate::groups::authorize(&state.db, &user, id).await?;
    let p = json_body(body)?.normalized();
    let n = sqlx::query("UPDATE groups SET meta_only = ?, max_days = ? WHERE id = ?")
        .bind(p.meta_only)
        .bind(p.max_days)
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("そのグループはありません".into()));
    }
    crate::audit::note(format!("グループ {id} の共有の決まり: {}", describe(p)));
    Ok(Json(crate::groups::list_for(&state.db, &user).await?))
}

fn describe(p: SharePolicy) -> String {
    let body = if p.meta_only {
        "題名だけ"
    } else {
        "PDF の中身も"
    };
    match p.max_days {
        0 => format!("{body}・期限の決まりなし"),
        d => format!("{body}・{d} 日まで"),
    }
}
