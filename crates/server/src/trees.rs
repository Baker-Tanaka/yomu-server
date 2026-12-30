//! 論文グラフのツリー（#100）: `/api/library/trees`。プロジェクトのように名前を付けて、保存した論文の親子（論文ツリー）を分けて整理する。
//!
//! - 論文は 1 つのツリーに入る。`tree_id = 0` は利用者ごとの「マイツリー」（今までの論文。名前を変えず、共有もしない）
//! - ツリーはメンバーに共有できる（読むだけ）。範囲はグループ（空なら全員）。共有されたツリーの論文は持ち主のもので、
//!   見る人は自分のマイライブラリなどには入れずに読む・開くだけにする
//! - ツリーを消すと、中の論文は「マイツリー」に移る（業務のデータを消さない）。論文とその下の論文は一緒に別のツリーへ移せる

use std::collections::HashSet;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::library::{
    DEFAULT_TREE_ID, DEFAULT_TREE_NAME, MAX_TREE_NAME_CHARS, MAX_TREES, MoveRequest, TreeInfo,
    TreePut, TreeUpdate, TreesResponse, descendants, normalize_tree_name,
};
use paper_reader_shared::sheaf::SheafKind;
use paper_reader_shared::sheaf_graph::{GraphNode, SheafGraph};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};

/// 見ているツリーの持ち主と読むだけかどうか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeView {
    pub owner_id: i64,
    pub owner: String,
    pub tree_id: i64,
    pub read_only: bool,
}

/// 自分のツリーと、自分に共有されたツリー（自分のものが先）。「マイツリー」はいつも先頭。
pub async fn list_trees(pool: &SqlitePool, user: &CurrentUser) -> sqlx::Result<Vec<TreeInfo>> {
    let rows: Vec<(i64, i64, String, String, bool)> = sqlx::query_as(
        "SELECT t.id, t.owner_id, t.name, COALESCE(u.name, ''), t.shared <> 0 FROM library_trees t
         LEFT JOIN users u ON u.id = t.owner_id
         WHERE t.owner_id = ?1 OR (t.shared <> 0 AND (
               NOT EXISTS (SELECT 1 FROM library_tree_groups g WHERE g.tree_id = t.id)
               OR EXISTS (SELECT 1 FROM library_tree_groups g
                          JOIN group_members m ON m.group_id = g.group_id
                          WHERE g.tree_id = t.id AND m.user_id = ?1)))
         ORDER BY (t.owner_id <> ?1), t.name COLLATE NOCASE, t.id",
    )
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    let counts: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT user_id, tree_id, COUNT(*) FROM library_nodes GROUP BY user_id, tree_id",
    )
    .fetch_all(pool)
    .await?;
    let count = |owner: i64, tree: i64| -> u32 {
        counts
            .iter()
            .find(|c| c.0 == owner && c.1 == tree)
            .map_or(0, |c| c.2 as u32)
    };
    let group_rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT g.tree_id, g.group_id, n.name FROM library_tree_groups g JOIN groups n ON n.id = g.group_id
         ORDER BY n.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?;
    let mut out = vec![TreeInfo {
        id: DEFAULT_TREE_ID,
        name: DEFAULT_TREE_NAME.into(),
        owner: user.name.clone(),
        mine: true,
        shared: false,
        groups: Vec::new(),
        group_names: Vec::new(),
        count: count(user.id, DEFAULT_TREE_ID),
    }];
    for (id, owner_id, name, owner, shared) in rows {
        let mine = owner_id == user.id;
        out.push(TreeInfo {
            id,
            name,
            owner: if mine { user.name.clone() } else { owner },
            mine,
            shared,
            groups: group_rows
                .iter()
                .filter(|g| g.0 == id)
                .map(|g| g.1)
                .collect(),
            group_names: group_rows
                .iter()
                .filter(|g| g.0 == id)
                .map(|g| g.2.clone())
                .collect(),
            count: count(owner_id, id),
        });
    }
    Ok(out)
}

pub async fn create_tree(pool: &SqlitePool, uid: i64, name: &str) -> AppResult<i64> {
    let name = normalize_tree_name(name).map_err(AppError::BadRequest)?;
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM library_trees WHERE owner_id = ?")
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= MAX_TREES {
        return Err(AppError::BadRequest(format!(
            "ツリーは {MAX_TREES} 個までです。使わないものを消してください"
        )));
    }
    check_name_free(&mut tx, uid, &name, 0).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO library_trees (owner_id, name, shared, created_at) VALUES (?, ?, 0, ?) RETURNING id",
    )
    .bind(uid)
    .bind(&name)
    .bind(now_secs())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// AI の下書きから作るツリーの論文。
pub struct NewNode {
    pub node: GraphNode,
    pub title: String,
    pub authors: Vec<String>,
}

/// あと 1 つツリーを作れるか。
pub async fn check_room(pool: &SqlitePool, uid: i64) -> AppResult<()> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM library_trees WHERE owner_id = ?")
        .bind(uid)
        .fetch_one(pool)
        .await?;
    if n as usize >= MAX_TREES {
        return Err(AppError::BadRequest(format!(
            "ツリーは {MAX_TREES} 個までです。使わないものを消してください"
        )));
    }
    Ok(())
}

/// 論文の入ったツリーを作る（同じ名前があれば番号を付ける）。もうツリーにある論文は動かさない。番号と名前を返す。
pub async fn create_with(
    pool: &SqlitePool,
    uid: i64,
    name: &str,
    papers: &[NewNode],
) -> AppResult<(i64, String)> {
    let base = normalize_tree_name(name).map_err(AppError::BadRequest)?;
    let taken: Vec<String> =
        sqlx::query_scalar("SELECT lower(name) FROM library_trees WHERE owner_id = ?")
            .bind(uid)
            .fetch_all(pool)
            .await?;
    let free = |n: &str| n != DEFAULT_TREE_NAME && !taken.contains(&n.to_lowercase());
    let numbered = |i: usize| {
        let tail = format!(" {i}");
        let head: String = base
            .chars()
            .take(MAX_TREE_NAME_CHARS - tail.len())
            .collect();
        format!("{}{tail}", head.trim_end())
    };
    let name = std::iter::once(base.clone())
        .chain((2..=MAX_TREES + 2).map(numbered))
        .find(|n| free(n))
        .unwrap_or(base.clone());
    let id = create_tree(pool, uid, &name).await?;
    let mut tx = pool.begin().await?;
    for p in papers {
        let authors = serde_json::to_string(&p.authors).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT OR IGNORE INTO library_nodes (user_id, paper_id, parent_id, title, authors, summary, added_at, tree_id)
             VALUES (?, ?, ?, ?, ?, '', ?, ?)",
        )
        .bind(uid)
        .bind(&p.node.id)
        .bind((!p.node.parent.is_empty()).then_some(&p.node.parent))
        .bind(p.title.chars().take(500).collect::<String>())
        .bind(authors)
        .bind(now_secs())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM library_suggestions WHERE user_id = ? AND paper_id = ?")
            .bind(uid)
            .bind(&p.node.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok((id, name))
}

/// 下書きから作ったツリーを、論文ごと消す。名前・共有・中身のどれかに手が入っていれば残す（消したら true）。
pub async fn remove_untouched(
    pool: &SqlitePool,
    uid: i64,
    id: i64,
    made: &SheafGraph,
) -> AppResult<bool> {
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT name, shared <> 0 FROM library_trees WHERE id = ? AND owner_id = ?")
            .bind(id)
            .bind(uid)
            .fetch_optional(pool)
            .await?;
    // 利用者が先に消していたら、それでよい
    let Some((name, shared)) = row else {
        return Ok(true);
    };
    let now: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT paper_id, parent_id FROM library_nodes WHERE user_id = ? AND tree_id = ?",
    )
    .bind(uid)
    .bind(id)
    .fetch_all(pool)
    .await?;
    let now: HashSet<(String, String)> = now
        .into_iter()
        .map(|(k, p)| (k, p.unwrap_or_default()))
        .collect();
    let then: HashSet<(String, String)> = made
        .papers
        .iter()
        .map(|n| (n.id.clone(), n.parent.clone()))
        .collect();
    if shared || name != made.name || now != then {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM library_nodes WHERE user_id = ? AND tree_id = ?")
        .bind(uid)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    delete_tree(pool, uid, id).await?;
    Ok(true)
}

/// 自分の中で同じ名前（大文字・小文字を区別しない。「マイツリー」も含む）が無いか。
async fn check_name_free(
    tx: &mut sqlx::SqliteConnection,
    uid: i64,
    name: &str,
    except: i64,
) -> AppResult<()> {
    let taken: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM library_trees WHERE owner_id = ? AND name = ? COLLATE NOCASE AND id <> ?",
    )
    .bind(uid)
    .bind(name)
    .bind(except)
    .fetch_optional(&mut *tx)
    .await?;
    if taken.is_some() || name == DEFAULT_TREE_NAME {
        return Err(AppError::BadRequest("同じ名前のツリーがあります".into()));
    }
    Ok(())
}

/// 名前・共有・範囲を変える（持ち主だけ。「マイツリー」は変えられない）。
pub async fn update_tree(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    req: &TreeUpdate,
) -> AppResult<()> {
    if id == DEFAULT_TREE_ID {
        return Err(AppError::BadRequest(
            "「マイツリー」の名前の変更・共有はできません。新しいツリーを作ってください".into(),
        ));
    }
    let owner: Option<i64> = sqlx::query_scalar("SELECT owner_id FROM library_trees WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    if owner != Some(user.id) {
        return Err(AppError::Forbidden("自分のツリーだけ変えられます".into()));
    }
    let groups = match &req.groups {
        Some(g) => Some(crate::groups::check_scope(pool, user, g).await?),
        None => None,
    };
    let mut tx = pool.begin().await?;
    if let Some(name) = &req.name {
        let name = normalize_tree_name(name).map_err(AppError::BadRequest)?;
        check_name_free(&mut tx, user.id, &name, id).await?;
        sqlx::query("UPDATE library_trees SET name = ? WHERE id = ?")
            .bind(&name)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(shared) = req.shared {
        sqlx::query("UPDATE library_trees SET shared = ? WHERE id = ?")
            .bind(shared)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(groups) = groups {
        sqlx::query("DELETE FROM library_tree_groups WHERE tree_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for g in groups {
            sqlx::query("INSERT INTO library_tree_groups (tree_id, group_id) VALUES (?, ?)")
                .bind(id)
                .bind(g)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// ツリーを消す（持ち主だけ。中の論文は「マイツリー」に移る）。
pub async fn delete_tree(pool: &SqlitePool, uid: i64, id: i64) -> AppResult<()> {
    if id == DEFAULT_TREE_ID {
        return Err(AppError::BadRequest("「マイツリー」は消せません".into()));
    }
    let owner: Option<i64> = sqlx::query_scalar("SELECT owner_id FROM library_trees WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    match owner {
        None => return Ok(()),
        Some(o) if o != uid => {
            return Err(AppError::Forbidden("自分のツリーだけ消せます".into()));
        }
        Some(_) => {}
    }
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE library_nodes SET tree_id = 0 WHERE user_id = ? AND tree_id = ?")
        .bind(uid)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM library_tree_groups WHERE tree_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    crate::sheaves::forget(&mut tx, SheafKind::Tree, id).await?;
    sqlx::query("DELETE FROM library_trees WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// 論文とその下の論文を別のツリーへ移す（親から離れていちばん上になる）。
pub async fn move_node(pool: &SqlitePool, uid: i64, paper_id: &str, tree_id: i64) -> AppResult<()> {
    let id = crate::biblio::valid_node_form(paper_id)?;
    check_own_tree(pool, uid, tree_id).await?;
    let nodes = crate::library::list_nodes(pool, uid).await?;
    if !nodes.iter().any(|n| n.paper_id == id) {
        return Err(AppError::NotFound("その論文はツリーにありません".into()));
    }
    let mut moving = descendants(&nodes, &id);
    moving.insert(id.clone());
    let mut tx = pool.begin().await?;
    for paper in &moving {
        sqlx::query("UPDATE library_nodes SET tree_id = ? WHERE user_id = ? AND paper_id = ?")
            .bind(tree_id)
            .bind(uid)
            .bind(paper)
            .execute(&mut *tx)
            .await?;
    }
    // 親から離れて、移した先のいちばん上になる
    sqlx::query("UPDATE library_nodes SET parent_id = NULL WHERE user_id = ? AND paper_id = ?")
        .bind(uid)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// 見たいツリー（`None`・0 は自分の「マイツリー」）を、見ていいか確かめて返す。
pub async fn resolve(
    pool: &SqlitePool,
    user: &CurrentUser,
    tree: Option<i64>,
) -> AppResult<TreeView> {
    let tree_id = tree.unwrap_or(DEFAULT_TREE_ID);
    let own = TreeView {
        owner_id: user.id,
        owner: user.name.clone(),
        tree_id,
        read_only: false,
    };
    if tree_id == DEFAULT_TREE_ID {
        return Ok(own);
    }
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT t.owner_id, COALESCE(u.name, '') FROM library_trees t LEFT JOIN users u ON u.id = t.owner_id
         WHERE t.id = ?1 AND (t.owner_id = ?2 OR (t.shared <> 0 AND (
               NOT EXISTS (SELECT 1 FROM library_tree_groups g WHERE g.tree_id = t.id)
               OR EXISTS (SELECT 1 FROM library_tree_groups g
                          JOIN group_members m ON m.group_id = g.group_id
                          WHERE g.tree_id = t.id AND m.user_id = ?2))))",
    )
    .bind(tree_id)
    .bind(user.id)
    .fetch_optional(pool)
    .await?;
    let Some((owner_id, owner)) = row else {
        return Err(AppError::NotFound("そのツリーは見られません".into()));
    };
    Ok(TreeView {
        read_only: owner_id != user.id,
        owner_id,
        owner,
        tree_id,
    })
}

/// 自分のツリーか（0 は常に自分のもの）。
pub async fn check_own_tree(pool: &SqlitePool, uid: i64, tree_id: i64) -> AppResult<()> {
    if tree_id == DEFAULT_TREE_ID {
        return Ok(());
    }
    let own: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM library_trees WHERE id = ? AND owner_id = ?")
            .bind(tree_id)
            .bind(uid)
            .fetch_optional(pool)
            .await?;
    if own.is_none() {
        return Err(AppError::NotFound(
            "そのツリーは自分のものではありません".into(),
        ));
    }
    Ok(())
}

// ───────────── ハンドラ ─────────────

/// `GET /api/library/trees`
pub async fn get_trees(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<TreesResponse>> {
    Ok(Json(TreesResponse {
        trees: list_trees(&state.db, &user).await?,
    }))
}

/// `POST /api/library/trees` — ツリーを作る。
pub async fn post_tree(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<TreePut>, JsonRejection>,
) -> AppResult<Json<TreesResponse>> {
    create_tree(&state.db, user.id, &json_body(body)?.name).await?;
    get_trees(State(state), user).await
}

/// `POST /api/library/trees/{id}` — 名前・共有・範囲を変える。
pub async fn post_tree_update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<TreeUpdate>, JsonRejection>,
) -> AppResult<Json<TreesResponse>> {
    update_tree(&state.db, &user, id, &json_body(body)?).await?;
    get_trees(State(state), user).await
}

/// `DELETE /api/library/trees/{id}` — ツリーを消す（中の論文は「マイツリー」へ）。
pub async fn delete_tree_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<TreesResponse>> {
    delete_tree(&state.db, user.id, id).await?;
    get_trees(State(state), user).await
}

/// `POST /api/library/move` — 論文とその下の論文を別のツリーへ。
pub async fn post_move(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<MoveRequest>, JsonRejection>,
) -> AppResult<StatusCode> {
    let req = json_body(body)?;
    move_node(&state.db, user.id, &req.paper_id, req.tree_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::{pool, user};
    use paper_reader_shared::group::GroupRole;
    use paper_reader_shared::library::LibraryPut;

    fn put(id: &str, parent: Option<&str>, tree: i64) -> LibraryPut {
        LibraryPut {
            paper_id: id.into(),
            parent_id: parent.map(Into::into),
            title: format!("T {id}"),
            authors: vec![],
            summary: String::new(),
            tree_id: tree,
        }
    }

    async fn tree_of(pool: &SqlitePool, uid: i64, id: &str) -> i64 {
        sqlx::query_scalar("SELECT tree_id FROM library_nodes WHERE user_id = ? AND paper_id = ?")
            .bind(uid)
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn trees_are_named_unique_per_owner_and_capped() {
        let pool = pool().await;
        let a = create_tree(&pool, 1, " 3D  プリンター ").await.unwrap();
        assert!(
            create_tree(&pool, 1, "3d プリンター").await.is_err(),
            "自分の中で同じ名前は不可"
        );
        assert!(
            create_tree(&pool, 2, "3D プリンター").await.is_ok(),
            "別の人なら作れる"
        );
        assert!(create_tree(&pool, 1, "").await.is_err());
        update_tree(
            &pool,
            &user(1, false),
            a,
            &TreeUpdate {
                name: Some("材料".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let list = list_trees(&pool, &user(1, false)).await.unwrap();
        assert_eq!(list[0].id, DEFAULT_TREE_ID);
        assert_eq!(list[0].name, DEFAULT_TREE_NAME);
        assert_eq!(list[1].name, "材料");
        assert!(list[1].mine);
        for i in 0..MAX_TREES - 1 {
            create_tree(&pool, 3, &format!("t{i}")).await.unwrap();
        }
        create_tree(&pool, 3, "last").await.unwrap();
        assert!(create_tree(&pool, 3, "over").await.is_err());
    }

    #[tokio::test]
    async fn papers_go_into_the_chosen_tree_and_follow_their_parent() {
        let pool = pool().await;
        let t = create_tree(&pool, 1, "P").await.unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00001", None, t))
            .await
            .unwrap();
        // 親があれば親のツリーに入る（tree_id を違うものにしても）
        crate::library::save_node(&pool, 1, &put("2301.00002", Some("2301.00001"), 0))
            .await
            .unwrap();
        // 何も言わなければマイツリー
        crate::library::save_node(&pool, 1, &put("2301.00003", None, 0))
            .await
            .unwrap();
        assert_eq!(tree_of(&pool, 1, "2301.00001").await, t);
        assert_eq!(tree_of(&pool, 1, "2301.00002").await, t);
        assert_eq!(tree_of(&pool, 1, "2301.00003").await, 0);
        // ほかの人のツリーには入れられない
        assert!(
            crate::library::save_node(&pool, 2, &put("2301.00009", None, t))
                .await
                .is_err()
        );
        assert!(
            crate::library::save_node(&pool, 1, &put("2301.00009", None, 9999))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn moving_takes_the_whole_branch_and_detaches_it() {
        let pool = pool().await;
        let t = create_tree(&pool, 1, "P").await.unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00001", None, 0))
            .await
            .unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00002", Some("2301.00001"), 0))
            .await
            .unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00003", Some("2301.00002"), 0))
            .await
            .unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00004", Some("2301.00001"), 0))
            .await
            .unwrap();
        // 2 とその下の 3 を P へ。2 は 1 から離れる。4 は残る
        move_node(&pool, 1, "2301.00002", t).await.unwrap();
        assert_eq!(tree_of(&pool, 1, "2301.00002").await, t);
        assert_eq!(tree_of(&pool, 1, "2301.00003").await, t);
        assert_eq!(tree_of(&pool, 1, "2301.00004").await, 0);
        let parent: Option<String> = sqlx::query_scalar(
            "SELECT parent_id FROM library_nodes WHERE user_id = 1 AND paper_id = '2301.00002'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(parent, None);
        // 3 の親は 2 のまま
        let parent3: Option<String> = sqlx::query_scalar(
            "SELECT parent_id FROM library_nodes WHERE user_id = 1 AND paper_id = '2301.00003'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(parent3.as_deref(), Some("2301.00002"));
        assert!(move_node(&pool, 1, "2301.00002", 9999).await.is_err());
        assert!(
            move_node(&pool, 2, "2301.00002", 0).await.is_err(),
            "ほかの人の論文は移せない"
        );
        assert!(
            move_node(&pool, 1, "2399.99999", 0).await.is_err(),
            "ツリーに無い論文"
        );
        let _ = descendants;
    }

    #[tokio::test]
    async fn deleting_a_tree_moves_its_papers_to_my_tree() {
        let pool = pool().await;
        let t = create_tree(&pool, 1, "P").await.unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00001", None, t))
            .await
            .unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00002", Some("2301.00001"), t))
            .await
            .unwrap();
        assert!(delete_tree(&pool, 2, t).await.is_err(), "持ち主だけ");
        delete_tree(&pool, 1, t).await.unwrap();
        assert_eq!(tree_of(&pool, 1, "2301.00001").await, 0);
        assert_eq!(tree_of(&pool, 1, "2301.00002").await, 0);
        assert_eq!(list_trees(&pool, &user(1, false)).await.unwrap().len(), 1);
        assert!(
            delete_tree(&pool, 1, DEFAULT_TREE_ID).await.is_err(),
            "マイツリーは消せない"
        );
    }

    #[tokio::test]
    async fn shared_trees_are_read_only_and_scoped_to_groups() {
        let pool = pool().await;
        let g = crate::groups::create_group(&pool, "G", 4).await.unwrap();
        crate::groups::set_member(&pool, g, 1, GroupRole::Member)
            .await
            .unwrap();
        crate::groups::set_member(&pool, g, 2, GroupRole::Member)
            .await
            .unwrap();
        let t = create_tree(&pool, 1, "共有する").await.unwrap();
        crate::library::save_node(&pool, 1, &put("2301.00001", None, t))
            .await
            .unwrap();
        // 共有していないあいだは本人だけ
        assert!(resolve(&pool, &user(2, false), Some(t)).await.is_err());
        // 全員に共有
        update_tree(
            &pool,
            &user(1, false),
            t,
            &TreeUpdate {
                shared: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let v = resolve(&pool, &user(3, false), Some(t)).await.unwrap();
        assert!(v.read_only);
        assert_eq!((v.owner_id, v.tree_id), (1, t));
        assert_eq!(v.owner, "alice");
        // グループだけに絞る: メンバー（b）は見え、d（3 = carol）は見えない
        update_tree(
            &pool,
            &user(1, false),
            t,
            &TreeUpdate {
                groups: Some(vec![g]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(resolve(&pool, &user(2, false), Some(t)).await.is_ok());
        assert!(resolve(&pool, &user(3, false), Some(t)).await.is_err());
        let b = list_trees(&pool, &user(2, false)).await.unwrap();
        let shared = b.iter().find(|x| x.id == t).unwrap();
        assert!(!shared.mine && shared.shared);
        assert_eq!(shared.owner, "alice");
        assert_eq!(shared.group_names, vec!["G"]);
        assert_eq!(shared.count, 1);
        assert!(
            list_trees(&pool, &user(3, false))
                .await
                .unwrap()
                .iter()
                .all(|x| x.id != t)
        );
        // 入っていないグループは選べない・持ち主以外は変えられない
        let other = crate::groups::create_group(&pool, "H", 4).await.unwrap();
        assert!(
            update_tree(
                &pool,
                &user(1, false),
                t,
                &TreeUpdate {
                    groups: Some(vec![other]),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        assert!(
            update_tree(
                &pool,
                &user(2, false),
                t,
                &TreeUpdate {
                    shared: Some(false),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        // 共有をやめると見えない。自分のものは常に見える（読むだけではない）
        update_tree(
            &pool,
            &user(1, false),
            t,
            &TreeUpdate {
                shared: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(resolve(&pool, &user(2, false), Some(t)).await.is_err());
        let own = resolve(&pool, &user(1, false), Some(t)).await.unwrap();
        assert!(!own.read_only);
        let default = resolve(&pool, &user(1, false), None).await.unwrap();
        assert_eq!((default.tree_id, default.read_only), (0, false));
        assert!(
            update_tree(
                &pool,
                &user(1, false),
                DEFAULT_TREE_ID,
                &TreeUpdate {
                    shared: Some(true),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
    }
}
