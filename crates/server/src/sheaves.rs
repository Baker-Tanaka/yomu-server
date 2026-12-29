//! Sheaf（#119）: `/api/sheaves`。論文整理のまとまりに、論文と、論文グラフのツリー・系統図を紐づける。
//!
//! - 自分の Sheaf だけを読み書きする。紐づけるのは自分が見られるツリー・系統図だけ
//! - 共有が止まって見られなくなったものは一覧に出さない（題名も返さない）。また見られるようになれば戻る
//! - 論文は鍵と、紐づけたときの題名を持つ。マイライブラリから外しても残る。見られなくなった PDF は出さない
//! - ツリー・系統図が消えたら、紐づけも消す（`forget`）

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use paper_reader_shared::mylib::is_article_key;
use paper_reader_shared::sheaf::{
    MAX_SHEAF_ITEMS, MAX_SHEAF_PAPERS, MAX_SHEAF_PAPERS_AT_ONCE, MAX_SHEAVES, SheafEntry,
    SheafInfo, SheafItem, SheafKind, SheafPaper, SheafPut, SheafUpdate, SheavesResponse, linkable,
    normalize_name, normalize_note, resolve,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};
use crate::read_later::{clean_authors, clean_text};

const MAX_TITLE_CHARS: usize = 500;

fn too_many_items() -> AppError {
    AppError::BadRequest(format!(
        "1 つの Sheaf に紐づけられるのは {MAX_SHEAF_ITEMS} 件までです"
    ))
}

/// いま見られるツリーと系統図。
async fn visible_entries(pool: &SqlitePool, user: &CurrentUser) -> AppResult<Vec<SheafEntry>> {
    let trees = crate::trees::list_trees(pool, user).await?;
    let charts = crate::lineage::list_charts(pool, user).await?;
    Ok(linkable(&trees, &charts))
}

/// 紐づける論文を確かめて、保存する形にする。題名・著者・URL は、マイライブラリにあればそちらを使う。
async fn check_papers(
    pool: &SqlitePool,
    uid: i64,
    papers: &[SheafPaper],
) -> AppResult<Vec<SheafPaper>> {
    if papers.is_empty() {
        return Ok(Vec::new());
    }
    let library = crate::my_library::list_items(pool, uid).await?;
    let mut out = Vec::with_capacity(papers.len());
    for p in papers {
        let key = crate::my_library::valid_tag_key(&p.key).map_err(AppError::BadRequest)?;
        if !crate::passages::readable(pool, uid, &key).await? {
            return Err(AppError::BadRequest(
                "その PDF は自分の PDF に無いので、紐づけられません".into(),
            ));
        }
        let known = library.iter().find(|i| i.paper_id == key);
        if known.is_none() && is_article_key(&key) {
            return Err(AppError::BadRequest(
                "ネット記事は、先にマイライブラリに登録してください".into(),
            ));
        }
        let title = clean_text(known.map_or(&p.title, |k| &k.title), MAX_TITLE_CHARS);
        if title.is_empty() {
            return Err(AppError::BadRequest("論文の題名がありません".into()));
        }
        out.push(SheafPaper {
            key,
            title,
            authors: clean_authors(known.map_or(&p.authors, |k| &k.authors)),
            url: known.map(|k| k.url.clone()).unwrap_or_default(),
            added_at: 0,
        });
    }
    Ok(out)
}

/// 自分の Sheaf か（ほかの人のものは、あることも知らせない）。
pub(crate) async fn check_owner(
    conn: &mut sqlx::SqliteConnection,
    uid: i64,
    id: i64,
) -> AppResult<()> {
    let own: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sheaves WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(uid)
        .fetch_optional(conn)
        .await?;
    own.map(|_| ())
        .ok_or_else(|| AppError::NotFound("その Sheaf はありません".into()))
}

/// 見られる Sheaf か: 自分のものか、共有の範囲に入っているもの（?1 が見る人）。
const VISIBLE: &str = "(s.user_id = ?1 OR (s.shared <> 0 AND (
    NOT EXISTS (SELECT 1 FROM sheaf_groups g WHERE g.sheaf_id = s.id)
    OR EXISTS (SELECT 1 FROM sheaf_groups g JOIN group_members m ON m.group_id = g.group_id
               WHERE g.sheaf_id = s.id AND m.user_id = ?1))))";

/// 見られる Sheaf の持ち主（見られなければ、あることも知らせない）。
pub(crate) async fn owner_of(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<i64> {
    let owner: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT s.user_id FROM sheaves s WHERE s.id = ?2 AND {VISIBLE}"
    )))
    .bind(user.id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    owner.ok_or_else(|| AppError::NotFound("その Sheaf はありません".into()))
}

/// 1 つの Sheaf の論文の鍵（社外秘のものも入る。持ち主の処理で使う）。
pub(crate) async fn paper_keys(pool: &SqlitePool, id: i64) -> sqlx::Result<HashSet<String>> {
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT item_key FROM sheaf_papers WHERE sheaf_id = ?")
            .bind(id)
            .fetch_all(pool)
            .await?;
    Ok(keys.into_iter().collect())
}

#[derive(sqlx::FromRow)]
struct SheafRow {
    id: i64,
    user_id: i64,
    owner: String,
    name: String,
    note: String,
    updated_at: i64,
    ai: bool,
    shared: bool,
}

type PaperRow = (i64, String, String, String, String, i64);

/// 見られる Sheaf（自分のものを、最後に変えた順。そのあとに共有されたもの）。
pub async fn list(pool: &SqlitePool, user: &CurrentUser) -> AppResult<Vec<SheafInfo>> {
    let rows: Vec<SheafRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT s.id, s.user_id, COALESCE(u.name, '') AS owner, s.name, s.note, s.updated_at, s.ai <> 0 AS ai,
                s.shared <> 0 AS shared
         FROM sheaves s LEFT JOIN users u ON u.id = s.user_id WHERE {VISIBLE}
         ORDER BY (s.user_id <> ?1), s.updated_at DESC, s.id DESC"
    )))
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids = serde_json::to_string(&rows.iter().map(|r| r.id).collect::<Vec<_>>())
        .map_err(|e| AppError::Internal(e.into()))?;
    let links: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT sheaf_id, kind, ref_id FROM sheaf_items WHERE sheaf_id IN (SELECT value FROM json_each(?)) ORDER BY id",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let groups: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT sheaf_id, group_id FROM sheaf_groups WHERE sheaf_id IN (SELECT value FROM json_each(?)) ORDER BY group_id",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let visible = visible_entries(pool, user).await?;
    // 期限が過ぎた・消した PDF は、題名も出さない
    let papers: Vec<PaperRow> = sqlx::query_as(
        "SELECT p.sheaf_id, p.item_key, p.title, p.authors, p.url, p.added_at FROM sheaf_papers p
         WHERE p.sheaf_id IN (SELECT value FROM json_each(?)) AND (p.item_key NOT LIKE 'pdf:%' OR EXISTS (
             SELECT 1 FROM pdf_docs d WHERE d.user_id = p.user_id AND 'pdf:' || d.sha256 = p.item_key
               AND (d.expires_at IS NULL OR d.expires_at > unixepoch())))
         ORDER BY p.id DESC",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let mut by_sheaf: HashMap<i64, Vec<SheafPaper>> = HashMap::new();
    for (sheaf, key, title, authors, url, added_at) in papers {
        by_sheaf.entry(sheaf).or_default().push(SheafPaper {
            key,
            title,
            authors: serde_json::from_str(&authors).unwrap_or_default(),
            url,
            added_at,
        });
    }
    let mut hidden: HashMap<i64, HashSet<String>> = HashMap::new();
    for r in rows.iter().filter(|r| r.user_id != user.id) {
        if let std::collections::hash_map::Entry::Vacant(e) = hidden.entry(r.user_id) {
            e.insert(crate::agent::hidden(pool, r.user_id).await?);
        }
    }
    let mut drafts = crate::sheaf_draft::marks(pool, user.id).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let mine = r.user_id == user.id;
            let items: Vec<SheafItem> = links
                .iter()
                .filter(|l| l.0 == r.id)
                .filter_map(|l| SheafKind::parse(&l.1).map(|kind| SheafItem { kind, id: l.2 }))
                // 0 は「見ている人のマイツリー」なので、ほかの人の Sheaf では出さない
                .filter(|i| mine || i.id != 0)
                .collect();
            let mut papers = by_sheaf.remove(&r.id).unwrap_or_default();
            if let Some(h) = hidden.get(&r.user_id).filter(|_| !mine) {
                papers.retain(|p| !h.contains(&p.key));
            }
            SheafInfo {
                id: r.id,
                name: r.name,
                note: r.note,
                items: resolve(&items, &visible),
                papers,
                updated_at: r.updated_at,
                mine,
                owner: r.owner,
                ai: mine && r.ai,
                shared: r.shared,
                groups: groups
                    .iter()
                    .filter(|g| mine && g.0 == r.id)
                    .map(|g| g.1)
                    .collect(),
                draft: drafts.remove(&r.id),
            }
        })
        .collect())
}

pub async fn create(pool: &SqlitePool, uid: i64, req: &SheafPut) -> AppResult<i64> {
    let name = normalize_name(&req.name).map_err(AppError::BadRequest)?;
    let note = normalize_note(&req.note).map_err(AppError::BadRequest)?;
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaves WHERE user_id = ?")
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= MAX_SHEAVES {
        return Err(AppError::BadRequest(format!(
            "Sheaf は {MAX_SHEAVES} 個までです。使わないものを消してください"
        )));
    }
    let id = sqlx::query_scalar(
        "INSERT INTO sheaves (user_id, name, note, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4) RETURNING id",
    )
    .bind(uid)
    .bind(&name)
    .bind(&note)
    .bind(now_secs())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// 名前・説明・紐づけを変える（自分の Sheaf だけ）。
pub async fn update(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    req: &SheafUpdate,
) -> AppResult<()> {
    let name = req.name.as_deref().map(normalize_name).transpose();
    let name = name.map_err(AppError::BadRequest)?;
    let note = req.note.as_deref().map(normalize_note).transpose();
    let note = note.map_err(AppError::BadRequest)?;
    if req.add.len() > MAX_SHEAF_ITEMS || req.remove.len() > MAX_SHEAF_ITEMS {
        return Err(too_many_items());
    }
    if req.add_papers.len() > MAX_SHEAF_PAPERS_AT_ONCE
        || req.remove_papers.len() > MAX_SHEAF_PAPERS_AT_ONCE
    {
        return Err(AppError::BadRequest(format!(
            "一度に変えられる論文は {MAX_SHEAF_PAPERS_AT_ONCE} 件までです"
        )));
    }
    let papers = check_papers(pool, user.id, &req.add_papers).await?;
    let groups = match &req.groups {
        Some(g) => Some(crate::groups::check_scope(pool, user, g).await?),
        None => None,
    };
    if !req.add.is_empty() {
        let visible = visible_entries(pool, user).await?;
        if resolve(&req.add, &visible).len() != req.add.len() {
            return Err(AppError::BadRequest(
                "その論文グラフ・系統図は見られないので、紐づけられません".into(),
            ));
        }
    }
    let mut tx = pool.begin().await?;
    check_owner(&mut tx, user.id, id).await?;
    sqlx::query(
        "UPDATE sheaves SET name = COALESCE(?, name), note = COALESCE(?, note), ai = COALESCE(?, ai),
            shared = COALESCE(?, shared), updated_at = ? WHERE id = ?",
    )
    .bind(name)
    .bind(note)
    .bind(req.ai)
    .bind(req.shared)
    .bind(now_secs())
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if let Some(groups) = groups {
        sqlx::query("DELETE FROM sheaf_groups WHERE sheaf_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for g in groups {
            sqlx::query("INSERT INTO sheaf_groups (sheaf_id, group_id) VALUES (?, ?)")
                .bind(id)
                .bind(g)
                .execute(&mut *tx)
                .await?;
        }
    }
    for item in &req.remove {
        sqlx::query("DELETE FROM sheaf_items WHERE sheaf_id = ? AND kind = ? AND ref_id = ?")
            .bind(id)
            .bind(item.kind.as_str())
            .bind(item.id)
            .execute(&mut *tx)
            .await?;
    }
    for item in &req.add {
        sqlx::query(
            "INSERT OR IGNORE INTO sheaf_items (sheaf_id, user_id, kind, ref_id) VALUES (?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user.id)
        .bind(item.kind.as_str())
        .bind(item.id)
        .execute(&mut *tx)
        .await?;
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_items WHERE sheaf_id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize > MAX_SHEAF_ITEMS {
        return Err(too_many_items());
    }
    for key in &req.remove_papers {
        sqlx::query("DELETE FROM sheaf_papers WHERE sheaf_id = ? AND item_key = ?")
            .bind(id)
            .bind(key.trim())
            .execute(&mut *tx)
            .await?;
    }
    for p in &papers {
        let authors = serde_json::to_string(&p.authors).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT OR IGNORE INTO sheaf_papers (sheaf_id, user_id, item_key, title, authors, url, added_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user.id)
        .bind(&p.key)
        .bind(&p.title)
        .bind(authors)
        .bind(&p.url)
        .bind(now_secs())
        .execute(&mut *tx)
        .await?;
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_papers WHERE sheaf_id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize > MAX_SHEAF_PAPERS {
        return Err(AppError::BadRequest(format!(
            "1 つの Sheaf に紐づけられる論文は {MAX_SHEAF_PAPERS} 件までです"
        )));
    }
    tx.commit().await?;
    Ok(())
}

/// 消す（自分の Sheaf だけ。紐づけた論文・ツリー・系統図は残る）。
pub async fn delete(pool: &SqlitePool, uid: i64, id: i64) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    check_owner(&mut tx, uid, id).await?;
    for sql in [
        "DELETE FROM sheaf_items WHERE sheaf_id = ?",
        "DELETE FROM sheaf_papers WHERE sheaf_id = ?",
        "DELETE FROM sheaf_drafts WHERE sheaf_id = ?",
        "DELETE FROM sheaf_groups WHERE sheaf_id = ?",
        "DELETE FROM sheaf_chats WHERE sheaf_id = ?",
        "DELETE FROM agent_runs WHERE sheaf_id = ?",
        "UPDATE watches SET sheaf_id = 0 WHERE sheaf_id = ?",
        "UPDATE researches SET sheaf_id = 0 WHERE sheaf_id = ?",
        "DELETE FROM sheaves WHERE id = ?",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// ツリー・系統図が消えたとき、どの Sheaf からも外す。
pub async fn forget(
    conn: &mut sqlx::SqliteConnection,
    kind: SheafKind,
    ref_id: i64,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sheaf_items WHERE kind = ? AND ref_id = ?")
        .bind(kind.as_str())
        .bind(ref_id)
        .execute(conn)
        .await?;
    Ok(())
}

// ───────────── ハンドラ ─────────────

/// `GET /api/sheaves`
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<SheavesResponse>> {
    Ok(Json(SheavesResponse {
        sheaves: list(&state.db, &user).await?,
    }))
}

/// `POST /api/sheaves` — 作る。
pub async fn post_create(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<SheafPut>, JsonRejection>,
) -> AppResult<Json<SheavesResponse>> {
    create(&state.db, user.id, &json_body(body)?).await?;
    get_list(State(state), user).await
}

/// `POST /api/sheaves/{id}` — 名前・説明・紐づけを変える。
pub async fn post_update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<SheafUpdate>, JsonRejection>,
) -> AppResult<Json<SheavesResponse>> {
    update(&state.db, &user, id, &json_body(body)?).await?;
    get_list(State(state), user).await
}

/// `DELETE /api/sheaves/{id}` — 消す（紐づけたものは残る）。
pub async fn delete_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<SheavesResponse>> {
    delete(&state.db, user.id, id).await?;
    get_list(State(state), user).await
}

#[cfg(test)]
#[path = "sheaves_tests.rs"]
mod tests;
