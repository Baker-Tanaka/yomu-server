//! グループ（#101）: `/api/groups`。共有の範囲を決めるメンバーの集まり。
//!
//! - グループを作る・消すのは Web アプリのアドミン。メンバーを入れる・外す・役割を変える・名前を変えるのは、
//!   Web アプリのアドミンとそのグループの管理者
//! - 見えるのは、入っているグループ（Web アプリのアドミンは全部）。メンバーの名前は同じグループの中で見える
//! - グループを消すと、そのグループだけに公開していた共有は取り消し、そのグループだけに共有していたツリーは自分だけに戻す
//!   （範囲が消えて全員に見えてしまわないように）

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use paper_reader_shared::governance::SharePolicy;
use paper_reader_shared::group::{
    GroupInfo, GroupMember, GroupPut, GroupRole, GroupsResponse, MAX_GROUP_MEMBERS, MAX_GROUPS,
    MAX_SHARE_GROUPS, MemberCandidate, MemberPut, can_manage, normalize_group_name,
};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};

/// グループを作る（名前は大文字・小文字を区別せず重ならない）。
pub async fn create_group(pool: &SqlitePool, name: &str, created_by: i64) -> AppResult<i64> {
    let name = normalize_group_name(name).map_err(AppError::BadRequest)?;
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM groups")
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= MAX_GROUPS {
        return Err(AppError::BadRequest(format!(
            "グループは {MAX_GROUPS} 個までです。使わないものを消してください"
        )));
    }
    let taken: Option<i64> = sqlx::query_scalar("SELECT 1 FROM groups WHERE name = ?")
        .bind(&name)
        .fetch_optional(&mut *tx)
        .await?;
    if taken.is_some() {
        return Err(AppError::BadRequest("同じ名前のグループがあります".into()));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO groups (name, created_by, created_at) VALUES (?, ?, ?) RETURNING id",
    )
    .bind(&name)
    .bind(created_by)
    .bind(now_secs())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn rename_group(pool: &SqlitePool, id: i64, name: &str) -> AppResult<()> {
    let name = normalize_group_name(name).map_err(AppError::BadRequest)?;
    let taken: Option<i64> = sqlx::query_scalar("SELECT 1 FROM groups WHERE name = ? AND id <> ?")
        .bind(&name)
        .bind(id)
        .fetch_optional(pool)
        .await?;
    if taken.is_some() {
        return Err(AppError::BadRequest("同じ名前のグループがあります".into()));
    }
    let n = sqlx::query("UPDATE groups SET name = ? WHERE id = ?")
        .bind(&name)
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("そのグループはありません".into()));
    }
    Ok(())
}

/// グループを消す（共有の範囲の後始末つき。上の説明）。
pub async fn delete_group(pool: &SqlitePool, id: i64, actor: i64) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    // このグループだけに公開していた共有は取り消す（範囲が消えて全員に見えないように。記録は残す）
    sqlx::query(
        "UPDATE shares SET revoked_at = ?1, revoked_by = ?2
         WHERE revoked_at IS NULL
           AND id IN (SELECT share_id FROM share_groups WHERE group_id = ?3)
           AND NOT EXISTS (SELECT 1 FROM share_groups o WHERE o.share_id = shares.id AND o.group_id <> ?3)",
    )
    .bind(now_secs())
    .bind(actor)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // このグループだけに共有していたツリーは自分だけに戻す
    sqlx::query(
        "UPDATE library_trees SET shared = 0
         WHERE id IN (SELECT tree_id FROM library_tree_groups WHERE group_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM library_tree_groups o WHERE o.tree_id = library_trees.id AND o.group_id <> ?1)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // 系統図も同じく、このグループだけに共有していたものは自分だけに戻す
    sqlx::query(
        "UPDATE lineage_charts SET shared = 0
         WHERE id IN (SELECT chart_id FROM lineage_chart_groups WHERE group_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM lineage_chart_groups o WHERE o.chart_id = lineage_charts.id AND o.group_id <> ?1)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // Sheaf も同じく、このグループだけに共有していたものは自分だけに戻す
    sqlx::query(
        "UPDATE sheaves SET shared = 0
         WHERE id IN (SELECT sheaf_id FROM sheaf_groups WHERE group_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM sheaf_groups o WHERE o.sheaf_id = sheaves.id AND o.group_id <> ?1)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // 新着のお知らせも同じ
    sqlx::query(
        "UPDATE watches SET shared = 0
         WHERE id IN (SELECT watch_id FROM watch_groups WHERE group_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM watch_groups o WHERE o.watch_id = watches.id AND o.group_id <> ?1)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    for sql in [
        "DELETE FROM watch_groups WHERE group_id = ?",
        "DELETE FROM sheaf_groups WHERE group_id = ?",
        "DELETE FROM share_groups WHERE group_id = ?",
        "DELETE FROM library_tree_groups WHERE group_id = ?",
        "DELETE FROM lineage_chart_groups WHERE group_id = ?",
        "DELETE FROM group_links WHERE group_id = ?",
        "DELETE FROM glossary_terms WHERE group_id = ?",
        "DELETE FROM group_comments WHERE group_id = ?",
        "DELETE FROM group_members WHERE group_id = ?",
        "DELETE FROM groups WHERE id = ?",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// メンバーに加える（入っていれば役割を変える）。
pub async fn set_member(
    pool: &SqlitePool,
    group_id: i64,
    user_id: i64,
    role: GroupRole,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    let group: Option<i64> = sqlx::query_scalar("SELECT 1 FROM groups WHERE id = ?")
        .bind(group_id)
        .fetch_optional(&mut *tx)
        .await?;
    if group.is_none() {
        return Err(AppError::NotFound("そのグループはありません".into()));
    }
    let user: Option<i64> = sqlx::query_scalar("SELECT 1 FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
    if user.is_none() {
        return Err(AppError::NotFound("その利用者はいません".into()));
    }
    let member: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM group_members WHERE group_id = ? AND user_id = ?")
            .bind(group_id)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
    if member.is_none() {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_members WHERE group_id = ?")
            .bind(group_id)
            .fetch_one(&mut *tx)
            .await?;
        if n as usize >= MAX_GROUP_MEMBERS {
            return Err(AppError::BadRequest(format!(
                "1 つのグループに入れられるのは {MAX_GROUP_MEMBERS} 人までです"
            )));
        }
    }
    sqlx::query(
        "INSERT INTO group_members (group_id, user_id, role, added_at) VALUES (?, ?, ?, ?)
         ON CONFLICT(group_id, user_id) DO UPDATE SET role = excluded.role",
    )
    .bind(group_id)
    .bind(user_id)
    .bind(role.as_str())
    .bind(now_secs())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn remove_member(pool: &SqlitePool, group_id: i64, user_id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM group_members WHERE group_id = ? AND user_id = ?")
        .bind(group_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// `user_id` のそのグループでの役割（入っていなければ None）。
pub async fn role_of(
    pool: &SqlitePool,
    group_id: i64,
    user_id: i64,
) -> sqlx::Result<Option<GroupRole>> {
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM group_members WHERE group_id = ? AND user_id = ?")
            .bind(group_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(role.as_deref().and_then(GroupRole::parse))
}

/// 見ている人に見えるグループ（Web アプリのアドミンは全部、ほかは入っているもの）。
pub async fn list_for(pool: &SqlitePool, user: &CurrentUser) -> sqlx::Result<GroupsResponse> {
    let groups: Vec<(i64, String, bool, i64)> = sqlx::query_as(
        "SELECT g.id, g.name, g.meta_only, g.max_days FROM groups g
         WHERE ?1 = 1 OR EXISTS (SELECT 1 FROM group_members m WHERE m.group_id = g.id AND m.user_id = ?2)
         ORDER BY g.name COLLATE NOCASE, g.id",
    )
    .bind(user.admin)
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    let rows: Vec<(i64, i64, String, String, bool)> = sqlx::query_as(
        "SELECT m.group_id, m.user_id, u.name, m.role, u.is_admin FROM group_members m
         JOIN users u ON u.id = m.user_id ORDER BY m.group_id, m.role, u.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?;
    let out = groups
        .into_iter()
        .map(|(id, name, meta_only, max_days)| {
            let members: Vec<GroupMember> = rows
                .iter()
                .filter(|r| r.0 == id)
                .filter_map(|(_, user_id, name, role, web_admin)| {
                    Some(GroupMember {
                        user_id: *user_id,
                        name: name.clone(),
                        role: GroupRole::parse(role)?,
                        web_admin: *web_admin,
                    })
                })
                .collect();
            let my_role = members
                .iter()
                .find(|m| m.user_id == user.id)
                .map(|m| m.role);
            GroupInfo {
                id,
                name,
                my_role,
                can_manage: can_manage(user.admin, my_role),
                members,
                policy: SharePolicy {
                    meta_only,
                    max_days,
                },
            }
        })
        .collect();
    Ok(GroupsResponse {
        groups: out,
        can_create: user.admin,
        everyone: crate::secrecy::everyone_policy(pool).await?,
    })
}

/// 共有の範囲に選べるグループの番号（入っているもの。Web アプリのアドミンは全部）。
pub async fn selectable_ids(pool: &SqlitePool, user: &CurrentUser) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "SELECT g.id FROM groups g
         WHERE ?1 = 1 OR EXISTS (SELECT 1 FROM group_members m WHERE m.group_id = g.id AND m.user_id = ?2)
         ORDER BY g.id",
    )
    .bind(user.admin)
    .bind(user.id)
    .fetch_all(pool)
    .await
}

/// `ids` が全部、`user` の選べるグループか（重なりは除く。多すぎ・知らない番号は Err）。
pub async fn check_scope(
    pool: &SqlitePool,
    user: &CurrentUser,
    ids: &[i64],
) -> AppResult<Vec<i64>> {
    let mut out: Vec<i64> = Vec::new();
    for id in ids {
        if !out.contains(id) {
            out.push(*id);
        }
    }
    if out.len() > MAX_SHARE_GROUPS {
        return Err(AppError::BadRequest(format!(
            "選べるグループは {MAX_SHARE_GROUPS} 個までです"
        )));
    }
    let allowed = selectable_ids(pool, user).await?;
    if out.iter().any(|id| !allowed.contains(id)) {
        return Err(AppError::BadRequest(
            "入っていないグループには共有できません".into(),
        ));
    }
    Ok(out)
}

// ───────────── ハンドラ ─────────────

/// `GET /api/groups`
pub async fn get_groups(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<GroupsResponse>> {
    Ok(Json(list_for(&state.db, &user).await?))
}

/// メンバーを管理できる人か確かめる（Web アプリのアドミンか、そのグループの管理者）。
pub(crate) async fn authorize(
    pool: &SqlitePool,
    user: &CurrentUser,
    group_id: i64,
) -> AppResult<()> {
    let role = role_of(pool, group_id, user.id).await?;
    if can_manage(user.admin, role) {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "グループの管理者か Web アプリのアドミンだけができます".into(),
        ))
    }
}

/// `POST /api/groups` — グループを作る（Web アプリのアドミンだけ）。
pub async fn post_group(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<GroupPut>, JsonRejection>,
) -> AppResult<Json<GroupsResponse>> {
    user.require_admin()?;
    create_group(&state.db, &json_body(body)?.name, user.id).await?;
    Ok(Json(list_for(&state.db, &user).await?))
}

/// `POST /api/groups/{id}` — 名前を変える。
pub async fn post_group_rename(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<GroupPut>, JsonRejection>,
) -> AppResult<Json<GroupsResponse>> {
    authorize(&state.db, &user, id).await?;
    rename_group(&state.db, id, &json_body(body)?.name).await?;
    Ok(Json(list_for(&state.db, &user).await?))
}

/// `DELETE /api/groups/{id}` — グループを消す（Web アプリのアドミンだけ）。
pub async fn delete_group_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<GroupsResponse>> {
    user.require_admin()?;
    delete_group(&state.db, id, user.id).await?;
    tracing::info!(by = %user.name, id, "group deleted");
    Ok(Json(list_for(&state.db, &user).await?))
}

/// `PUT /api/groups/{id}/members` — メンバーに加える・役割を変える。
pub async fn put_member(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<MemberPut>, JsonRejection>,
) -> AppResult<Json<GroupsResponse>> {
    authorize(&state.db, &user, id).await?;
    let req = json_body(body)?;
    set_member(&state.db, id, req.user_id, req.role).await?;
    Ok(Json(list_for(&state.db, &user).await?))
}

#[derive(Debug, Deserialize)]
pub struct MemberQuery {
    pub user_id: i64,
}

/// `DELETE /api/groups/{id}/members?user_id=` — メンバーから外す（自分が抜けるのは誰でもできる）。
pub async fn delete_member(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    query: Result<Query<MemberQuery>, QueryRejection>,
) -> AppResult<Json<GroupsResponse>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("user_id を指定してください".into()))?;
    if q.user_id != user.id {
        authorize(&state.db, &user, id).await?;
    }
    remove_member(&state.db, id, q.user_id).await?;
    Ok(Json(list_for(&state.db, &user).await?))
}

/// `GET /api/members` — メンバーに加えられる利用者（Web アプリのアドミンかグループの管理者だけ）。
pub async fn get_candidates(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Vec<MemberCandidate>>> {
    let is_group_admin: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM group_members WHERE user_id = ? AND role = 'admin' LIMIT 1",
    )
    .bind(user.id)
    .fetch_optional(&state.db)
    .await?;
    if !user.admin && is_group_admin.is_none() {
        return Err(AppError::Forbidden(
            "グループの管理者か Web アプリのアドミンだけが使えます".into(),
        ));
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, name FROM users ORDER BY name COLLATE NOCASE")
            .fetch_all(&state.db)
            .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, name)| MemberCandidate { id, name })
            .collect(),
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) async fn pool() -> SqlitePool {
        crate::test_db::with_users(&[
            (1, "alice", false),
            (2, "bob", false),
            (3, "carol", false),
            (4, "root", true),
        ])
        .await
    }

    pub(crate) fn user(id: i64, admin: bool) -> CurrentUser {
        CurrentUser {
            id,
            name: format!("u{id}"),
            admin,
        }
    }

    #[tokio::test]
    async fn groups_have_unique_names_and_can_be_renamed() {
        let pool = pool().await;
        let a = create_group(&pool, " 材料  班 ", 4).await.unwrap();
        assert!(
            create_group(&pool, "材料 班", 4).await.is_err(),
            "同じ名前は作れない"
        );
        assert!(create_group(&pool, "", 4).await.is_err());
        let b = create_group(&pool, "ロボット班", 4).await.unwrap();
        assert!(rename_group(&pool, b, "材料 班").await.is_err());
        rename_group(&pool, b, "制御班").await.unwrap();
        let all = list_for(&pool, &user(4, true)).await.unwrap();
        let names: Vec<&str> = all.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["制御班", "材料 班"], "名前順");
        assert_eq!(a, all.groups[1].id);
    }

    #[tokio::test]
    async fn members_roles_and_what_each_person_can_see() {
        let pool = pool().await;
        let g = create_group(&pool, "G", 4).await.unwrap();
        let other = create_group(&pool, "H", 4).await.unwrap();
        set_member(&pool, g, 1, GroupRole::Admin).await.unwrap();
        set_member(&pool, g, 2, GroupRole::Member).await.unwrap();
        set_member(&pool, other, 3, GroupRole::Member)
            .await
            .unwrap();
        // 役割を変える（行は増えない）
        set_member(&pool, g, 2, GroupRole::Admin).await.unwrap();
        set_member(&pool, g, 2, GroupRole::Member).await.unwrap();
        assert!(
            set_member(&pool, g, 99, GroupRole::Member).await.is_err(),
            "いない利用者"
        );
        assert!(
            set_member(&pool, 999, 1, GroupRole::Member).await.is_err(),
            "いないグループ"
        );
        assert_eq!(role_of(&pool, g, 2).await.unwrap(), Some(GroupRole::Member));
        assert_eq!(role_of(&pool, g, 3).await.unwrap(), None);

        // 入っているグループだけが見える。メンバーを管理できるのは管理者
        let alice = list_for(&pool, &user(1, false)).await.unwrap();
        assert_eq!(alice.groups.len(), 1);
        assert!(!alice.can_create);
        assert!(alice.groups[0].can_manage);
        assert_eq!(alice.groups[0].my_role, Some(GroupRole::Admin));
        assert_eq!(alice.groups[0].members.len(), 2);
        let bob = list_for(&pool, &user(2, false)).await.unwrap();
        assert!(!bob.groups[0].can_manage);
        let root = list_for(&pool, &user(4, true)).await.unwrap();
        assert!(root.can_create);
        assert_eq!(root.groups.len(), 2);
        assert!(root.groups.iter().all(|g| g.can_manage));
        assert_eq!(
            root.groups[0].my_role, None,
            "アドミンは入っていなくても見える"
        );
        assert!(
            list_for(&pool, &user(99, false))
                .await
                .unwrap()
                .groups
                .is_empty()
        );

        remove_member(&pool, g, 2).await.unwrap();
        assert_eq!(role_of(&pool, g, 2).await.unwrap(), None);
    }

    #[tokio::test]
    async fn sharing_scope_only_allows_own_groups() {
        let pool = pool().await;
        let g = create_group(&pool, "G", 4).await.unwrap();
        let h = create_group(&pool, "H", 4).await.unwrap();
        set_member(&pool, g, 1, GroupRole::Member).await.unwrap();
        assert_eq!(
            selectable_ids(&pool, &user(1, false)).await.unwrap(),
            vec![g]
        );
        assert_eq!(
            selectable_ids(&pool, &user(4, true)).await.unwrap().len(),
            2
        );
        assert_eq!(
            check_scope(&pool, &user(1, false), &[g, g]).await.unwrap(),
            vec![g]
        );
        assert!(
            check_scope(&pool, &user(1, false), &[h]).await.is_err(),
            "入っていないグループには公開できない"
        );
        assert!(check_scope(&pool, &user(1, false), &[12345]).await.is_err());
        assert_eq!(
            check_scope(&pool, &user(4, true), &[g, h])
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            check_scope(&pool, &user(1, false), &[])
                .await
                .unwrap()
                .is_empty(),
            "空は全員"
        );
        let many: Vec<i64> = (1..=11).collect();
        assert!(check_scope(&pool, &user(4, true), &many).await.is_err());
    }

    #[tokio::test]
    async fn deleting_a_group_never_widens_what_was_shared() {
        let pool = pool().await;
        let g = create_group(&pool, "G", 4).await.unwrap();
        let h = create_group(&pool, "H", 4).await.unwrap();
        // G だけに公開、G と H に公開、全員に公開
        for (id, groups) in [(1, vec![g]), (2, vec![g, h]), (3, vec![])] {
            sqlx::query("INSERT INTO shares (id, owner_id, kind, ref_id, title, listed, created_at) VALUES (?, 1, 'paper', ?, 't', 1, 0)")
                .bind(id)
                .bind(format!("2301.0000{id}"))
                .execute(&pool)
                .await
                .unwrap();
            for gid in groups {
                sqlx::query("INSERT INTO share_groups (share_id, group_id) VALUES (?, ?)")
                    .bind(id)
                    .bind(gid)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }
        // G だけに共有したツリーと、G と H に共有したツリー
        for (id, groups) in [(1, vec![g]), (2, vec![g, h])] {
            sqlx::query("INSERT INTO library_trees (id, owner_id, name, shared, created_at) VALUES (?, 1, 't', 1, 0)")
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
            for gid in groups {
                sqlx::query("INSERT INTO library_tree_groups (tree_id, group_id) VALUES (?, ?)")
                    .bind(id)
                    .bind(gid)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }
        set_member(&pool, g, 2, GroupRole::Member).await.unwrap();
        delete_group(&pool, g, 4).await.unwrap();
        let revoked: Vec<(i64, bool)> =
            sqlx::query_as("SELECT id, revoked_at IS NOT NULL FROM shares ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(revoked, vec![(1, true), (2, false), (3, false)]);
        let shared: Vec<(i64, i64)> =
            sqlx::query_as("SELECT id, shared FROM library_trees ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(shared, vec![(1, 0), (2, 1)]);
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_members WHERE group_id = ?")
            .bind(g)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
        assert_eq!(
            list_for(&pool, &user(4, true)).await.unwrap().groups.len(),
            1
        );
    }

    #[tokio::test]
    async fn group_count_is_capped() {
        let pool = pool().await;
        for i in 0..MAX_GROUPS {
            create_group(&pool, &format!("g{i}"), 4).await.unwrap();
        }
        assert!(create_group(&pool, "one more", 4).await.is_err());
        let g = 1;
        for i in 0..MAX_GROUP_MEMBERS.min(3) {
            sqlx::query("INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (?, ?, 'x', 0, 0)")
                .bind(100 + i as i64)
                .bind(format!("m{i}"))
                .execute(&pool)
                .await
                .unwrap();
            set_member(&pool, g, 100 + i as i64, GroupRole::Member)
                .await
                .unwrap();
        }
    }
}
