//! 抄読会のコメント（`/api/groups/{id}/comments`・`/api/groups/{id}/discussions`）。グループのメンバーだけが読み書きできる。

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use paper_reader_shared::discussion::{
    Comment, CommentPut, CommentsResponse, Discussion, MAX_COMMENT_CHARS, MAX_COMMENTS,
    MAX_QUOTE_CHARS,
};
use paper_reader_shared::governance::Secrecy;
use paper_reader_shared::group::can_manage;
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::my_library::valid_tag_key;
use crate::passages::{KeyQuery, key_of};
use crate::read_later::clean_text;

/// メンバーか確かめ、ほかの人のコメントも消せる人（グループの管理者）なら true。
/// アドミンでも、入っていないグループの議論は読めない。
async fn check_member(pool: &SqlitePool, user: &CurrentUser, group_id: i64) -> AppResult<bool> {
    let role = crate::groups::role_of(pool, group_id, user.id).await?;
    if role.is_none() {
        return Err(AppError::Forbidden(
            "グループのメンバーだけが抄読会を読み書きできます".into(),
        ));
    }
    Ok(can_manage(user.admin, role))
}

type Row = (i64, i64, i64, Option<String>, i64, String, String, i64);

async fn list(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
    key: &str,
) -> AppResult<Vec<Comment>> {
    let manager = check_member(pool, user, group_id).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.parent_id, c.user_id, u.name, c.loc, c.quote, c.body, c.created_at
         FROM group_comments c LEFT JOIN users u ON u.id = c.user_id
         WHERE c.group_id = ? AND c.item_key = ? ORDER BY c.loc, c.created_at, c.id",
    )
    .bind(group_id)
    .bind(key)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, parent_id, by, name, loc, quote, body, created_at)| Comment {
                id,
                parent_id,
                author: name.unwrap_or_else(|| "退会した利用者".into()),
                loc: loc as u32,
                quote,
                body,
                created_at,
                can_delete: manager || by == user.id,
            },
        )
        .collect())
}

async fn add(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
    req: &CommentPut,
) -> AppResult<()> {
    check_member(pool, user, group_id).await?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    if crate::secrecy::effective(pool, user.id, &key).await? == Some(Secrecy::Secret) {
        return Err(AppError::BadRequest(
            "区分が「極秘」のものは、抄読会で話し合えません".into(),
        ));
    }
    let body = req.body.trim();
    if body.is_empty() || body.chars().count() > MAX_COMMENT_CHARS {
        return Err(AppError::BadRequest(format!(
            "コメントは 1〜{MAX_COMMENT_CHARS} 文字で書いてください"
        )));
    }
    if req.parent_id != 0 {
        // 返信は、同じ論文の始まりのコメントにだけ付ける（入れ子は 1 段）
        let ok: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM group_comments WHERE id = ? AND group_id = ? AND item_key = ? AND parent_id = 0",
        )
        .bind(req.parent_id)
        .bind(group_id)
        .bind(&key)
        .fetch_optional(pool)
        .await?;
        if ok.is_none() {
            return Err(AppError::NotFound("返信先のコメントがありません".into()));
        }
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_comments WHERE group_id = ? AND item_key = ?",
    )
    .bind(group_id)
    .bind(&key)
    .fetch_one(pool)
    .await?;
    if n >= MAX_COMMENTS {
        return Err(AppError::BadRequest(format!(
            "コメントは 1 つの論文に {MAX_COMMENTS} 件までです"
        )));
    }
    sqlx::query(
        "INSERT INTO group_comments (group_id, user_id, item_key, title, loc, quote, body, parent_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(group_id)
    .bind(user.id)
    .bind(&key)
    .bind(clean_text(&req.title, 500))
    .bind(req.loc)
    .bind(clean_text(&req.quote, MAX_QUOTE_CHARS))
    .bind(body)
    .bind(req.parent_id)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

/// コメントを消す（本人かグループの管理者）。返信は残る。
async fn remove(pool: &SqlitePool, user: &CurrentUser, group_id: i64, id: i64) -> AppResult<()> {
    let manager = check_member(pool, user, group_id).await?;
    let by: Option<i64> =
        sqlx::query_scalar("SELECT user_id FROM group_comments WHERE id = ? AND group_id = ?")
            .bind(id)
            .bind(group_id)
            .fetch_optional(pool)
            .await?;
    match by {
        None => return Err(AppError::NotFound("そのコメントはありません".into())),
        Some(by) if by != user.id && !manager => {
            return Err(AppError::Forbidden(
                "消せるのは、書いた本人とグループの管理者だけです".into(),
            ));
        }
        Some(_) => {}
    }
    sqlx::query("DELETE FROM group_comments WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// `GET /api/groups/{id}/comments?key=`
pub async fn get_comments(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    query: Result<Query<KeyQuery>, QueryRejection>,
) -> AppResult<Json<CommentsResponse>> {
    let key = key_of(query)?;
    let comments = list(&state.db, &user, id, &key).await?;
    Ok(Json(CommentsResponse { comments }))
}

/// `POST /api/groups/{id}/comments`
pub async fn post_comment(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<CommentPut>, JsonRejection>,
) -> AppResult<Json<CommentsResponse>> {
    let req = json_body(body)?;
    add(&state.db, &user, id, &req).await?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    let comments = list(&state.db, &user, id, &key).await?;
    Ok(Json(CommentsResponse { comments }))
}

/// `DELETE /api/groups/{id}/comments/{comment_id}`
pub async fn delete_comment(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, comment_id)): Path<(i64, i64)>,
) -> AppResult<StatusCode> {
    remove(&state.db, &user, id, comment_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/groups/{id}/discussions` — 話し合っている論文（最近のものから）。
pub async fn get_discussions(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Vec<Discussion>>> {
    check_member(&state.db, &user, id).await?;
    let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT item_key, MAX(title), COUNT(*), MAX(created_at) FROM group_comments
         WHERE group_id = ? GROUP BY item_key ORDER BY MAX(created_at) DESC LIMIT 200",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(key, title, count, last_at)| Discussion {
                key,
                title,
                count,
                last_at,
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::group::GroupRole;

    fn user(id: i64) -> CurrentUser {
        CurrentUser {
            id,
            name: format!("u{id}"),
            admin: id == 9,
        }
    }

    fn put(body: &str, parent_id: i64) -> CommentPut {
        CommentPut {
            key: "1706.03762".into(),
            title: "T".into(),
            loc: 3,
            body: body.into(),
            parent_id,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn only_members_read_and_write() {
        let pool = crate::test_db::with_users(&[
            (1, "a", false),
            (2, "b", false),
            (3, "c", false),
            (9, "r", true),
        ])
        .await;
        let g = crate::groups::create_group(&pool, "G", 9).await.unwrap();
        crate::groups::set_member(&pool, g, 1, GroupRole::Member)
            .await
            .unwrap();
        crate::groups::set_member(&pool, g, 2, GroupRole::Admin)
            .await
            .unwrap();
        add(&pool, &user(1), g, &put("質問", 0)).await.unwrap();
        let root = list(&pool, &user(2), g, "1706.03762").await.unwrap()[0].id;
        add(&pool, &user(2), g, &put("返事", root)).await.unwrap();
        // 入れ子は 1 段まで。入っていない人は、アドミンでも読めない
        let reply = list(&pool, &user(2), g, "1706.03762").await.unwrap()[1].id;
        assert!(add(&pool, &user(1), g, &put("x", reply)).await.is_err());
        assert!(add(&pool, &user(1), g, &put(" ", 0)).await.is_err());
        for u in [3, 9] {
            assert!(list(&pool, &user(u), g, "1706.03762").await.is_err());
            assert!(add(&pool, &user(u), g, &put("x", 0)).await.is_err());
        }
        // 本人か管理者だけが消せる
        assert!(remove(&pool, &user(1), g, reply).await.is_err());
        remove(&pool, &user(2), g, root).await.unwrap();
        assert_eq!(
            list(&pool, &user(1), g, "1706.03762").await.unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn secret_papers_are_not_discussed() {
        let pool = crate::test_db::with_users(&[(1, "a", false), (9, "r", true)]).await;
        let g = crate::groups::create_group(&pool, "G", 9).await.unwrap();
        crate::groups::set_member(&pool, g, 1, GroupRole::Member)
            .await
            .unwrap();
        crate::secrecy::set(&pool, 1, "1706.03762", Some(Secrecy::Secret))
            .await
            .unwrap();
        assert!(add(&pool, &user(1), g, &put("x", 0)).await.is_err());
    }
}
