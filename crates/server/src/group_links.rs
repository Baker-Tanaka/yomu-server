//! 共有グループのリンク集（#107）: `/api/groups/{id}/links`。Teams・共有フォルダなどのリンクを、グループのメンバーで登録して見る。
//!
//! - 見る・登録するのはグループのメンバー（と Web アプリのアドミン）。消すのは登録した本人・グループの管理者・Web アプリのアドミン
//! - URL は `paper_reader_shared::group_link::normalize_link` で確かめる（javascript: などは登録させない）
//! - サーバーはリンクの先を取りに行かない（覚えるだけ）

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use paper_reader_shared::group::{GroupRole, can_manage};
use paper_reader_shared::group_link::{
    GroupLink, GroupLinkPut, GroupLinksResponse, MAX_GROUP_LINKS, normalize_link,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};
use crate::groups::role_of;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// グループの中の役割（入っていなければ、Web アプリのアドミンのほかは見せない）。
async fn member_role(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
) -> AppResult<Option<GroupRole>> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM groups WHERE id = ?")
        .bind(group_id)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound("そのグループはありません".into()));
    }
    let role = role_of(pool, group_id, user.id).await?;
    if role.is_none() && !user.admin {
        return Err(AppError::Forbidden(
            "グループのメンバーだけがリンク集を使えます".into(),
        ));
    }
    Ok(role)
}

/// 一覧の 1 行（番号・名前・URL・ひとこと・登録した人の番号と名前・登録の時刻）
type LinkRow = (i64, String, String, String, i64, Option<String>, i64);

pub async fn list_links(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
) -> AppResult<Vec<GroupLink>> {
    let role = member_role(pool, user, group_id).await?;
    let manager = can_manage(user.admin, role);
    let rows: Vec<LinkRow> = sqlx::query_as(
        "SELECT l.id, l.title, l.url, l.note, l.created_by, u.name, l.created_at
         FROM group_links l LEFT JOIN users u ON u.id = l.created_by
         WHERE l.group_id = ? ORDER BY l.created_at DESC, l.id DESC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, url, note, by, name, created_at)| GroupLink {
            id,
            title,
            url,
            note,
            added_by: name.unwrap_or_else(|| "（消えた利用者）".into()),
            can_delete: manager || by == user.id,
            created_at,
        })
        .collect())
}

pub async fn add_link(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
    put: &GroupLinkPut,
) -> AppResult<()> {
    member_role(pool, user, group_id).await?;
    let link = normalize_link(put).map_err(AppError::BadRequest)?;
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_links WHERE group_id = ?")
        .bind(group_id)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= MAX_GROUP_LINKS {
        return Err(AppError::BadRequest(format!(
            "リンクは 1 つのグループに {MAX_GROUP_LINKS} 個までです"
        )));
    }
    sqlx::query(
        "INSERT INTO group_links (group_id, title, url, note, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(group_id)
    .bind(&link.title)
    .bind(&link.url)
    .bind(&link.note)
    .bind(user.id)
    .bind(now_secs())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn delete_link(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
    link_id: i64,
) -> AppResult<()> {
    let role = member_role(pool, user, group_id).await?;
    let by: Option<i64> =
        sqlx::query_scalar("SELECT created_by FROM group_links WHERE id = ? AND group_id = ?")
            .bind(link_id)
            .bind(group_id)
            .fetch_optional(pool)
            .await?;
    let Some(by) = by else {
        return Ok(());
    };
    if by != user.id && !can_manage(user.admin, role) {
        return Err(AppError::Forbidden(
            "登録した人かグループの管理者だけが消せます".into(),
        ));
    }
    sqlx::query("DELETE FROM group_links WHERE id = ?")
        .bind(link_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ───────────── ハンドラ ─────────────

fn parse<T>(body: Result<Json<T>, JsonRejection>) -> AppResult<T> {
    body.map(|Json(v)| v)
        .map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))
}

/// `GET /api/groups/{id}/links`
pub async fn get_links(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<GroupLinksResponse>> {
    Ok(Json(GroupLinksResponse {
        links: list_links(&state.db, &user, id).await?,
    }))
}

/// `POST /api/groups/{id}/links` — 登録して、新しい一覧を返す。
pub async fn post_link(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<GroupLinkPut>, JsonRejection>,
) -> AppResult<Json<GroupLinksResponse>> {
    add_link(&state.db, &user, id, &parse(body)?).await?;
    Ok(Json(GroupLinksResponse {
        links: list_links(&state.db, &user, id).await?,
    }))
}

/// `DELETE /api/groups/{id}/links/{link_id}` — 消して、新しい一覧を返す。
pub async fn delete_link_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, link_id)): Path<(i64, i64)>,
) -> AppResult<Json<GroupLinksResponse>> {
    delete_link(&state.db, &user, id, link_id).await?;
    Ok(Json(GroupLinksResponse {
        links: list_links(&state.db, &user, id).await?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::{pool, user};

    fn put(title: &str, url: &str) -> GroupLinkPut {
        GroupLinkPut {
            title: title.into(),
            url: url.into(),
            note: String::new(),
        }
    }

    async fn group(pool: &SqlitePool) -> i64 {
        let g = crate::groups::create_group(pool, "研究室", 4)
            .await
            .unwrap();
        crate::groups::set_member(pool, g, 1, GroupRole::Admin)
            .await
            .unwrap();
        crate::groups::set_member(pool, g, 2, GroupRole::Member)
            .await
            .unwrap();
        g
    }

    #[tokio::test]
    async fn members_see_and_add_links_and_outsiders_cannot() {
        let pool = pool().await;
        let g = group(&pool).await;
        add_link(
            &pool,
            &user(2, false),
            g,
            &put("Teams", "https://teams.microsoft.com/l/x"),
        )
        .await
        .unwrap();
        add_link(
            &pool,
            &user(1, false),
            g,
            &put("共有フォルダ", "\\\\srv\\lab"),
        )
        .await
        .unwrap();
        let links = list_links(&pool, &user(2, false), g).await.unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(
            links.iter().find(|l| l.title == "Teams").unwrap().added_by,
            "bob"
        );
        // carol（3）は入っていない。Web アプリのアドミン（4）は見られる
        assert!(matches!(
            list_links(&pool, &user(3, false), g).await,
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            add_link(&pool, &user(3, false), g, &put("x", "https://x")).await,
            Err(AppError::Forbidden(_))
        ));
        assert_eq!(list_links(&pool, &user(4, true), g).await.unwrap().len(), 2);
        assert!(matches!(
            list_links(&pool, &user(1, false), 999).await,
            Err(AppError::NotFound(_))
        ));
        // 危ない URL は登録しない
        assert!(matches!(
            add_link(&pool, &user(2, false), g, &put("x", "javascript:alert(1)")).await,
            Err(AppError::BadRequest(_))
        ));
    }

    #[tokio::test]
    async fn only_the_author_or_managers_can_delete() {
        let pool = pool().await;
        let g = group(&pool).await;
        crate::groups::set_member(&pool, g, 3, GroupRole::Member)
            .await
            .unwrap();
        add_link(&pool, &user(2, false), g, &put("b", "https://b"))
            .await
            .unwrap();
        let id = list_links(&pool, &user(2, false), g).await.unwrap()[0].id;
        // 同じグループのメンバーでも、ほかの人のリンクは消せない（消せる印も付かない）
        assert!(!list_links(&pool, &user(3, false), g).await.unwrap()[0].can_delete);
        assert!(matches!(
            delete_link(&pool, &user(3, false), g, id).await,
            Err(AppError::Forbidden(_))
        ));
        // グループの管理者（1）は消せる
        assert!(list_links(&pool, &user(1, false), g).await.unwrap()[0].can_delete);
        delete_link(&pool, &user(1, false), g, id).await.unwrap();
        assert!(
            list_links(&pool, &user(2, false), g)
                .await
                .unwrap()
                .is_empty()
        );
        // 本人も消せる
        add_link(&pool, &user(3, false), g, &put("c", "https://c"))
            .await
            .unwrap();
        let id = list_links(&pool, &user(3, false), g).await.unwrap()[0].id;
        delete_link(&pool, &user(3, false), g, id).await.unwrap();
    }

    #[tokio::test]
    async fn links_are_capped_and_go_away_with_the_group() {
        let pool = pool().await;
        let g = group(&pool).await;
        for i in 0..MAX_GROUP_LINKS {
            add_link(
                &pool,
                &user(1, false),
                g,
                &put(&format!("l{i}"), "https://x"),
            )
            .await
            .unwrap();
        }
        assert!(matches!(
            add_link(&pool, &user(1, false), g, &put("over", "https://x")).await,
            Err(AppError::BadRequest(_))
        ));
        crate::groups::delete_group(&pool, g, 4).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_links")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }
}
