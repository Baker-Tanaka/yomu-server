//! 共有公開（`/api/shares`）。
//!
//! - 利用者が公開した論文・PDF は、ログインしている全員が「共有された論文」から開ける（listed）。
//!   論文の本文と解説のキャッシュはもともと全員で共有しているので、論文は ID を知らせるだけ。
//!   PDF は開いた人の PDF に加える（`/api/pdfs/shared/{key}`。中身は全員で 1 つ）
//! - PDF の共有リンクをコピーしたときは、一覧に出さない共有（listed = false）として記録する
//! - 取り消せるのは公開した本人と管理者。取り消しても行は消さず、取り消した時刻と人を残す。
//!   取り消した PDF は新しく取り込めないが、すでに取り込んだ人の手元のものは消さない
//! - 単語帳・付箋・履歴・知識など、論文そのもの以外の個人のデータは共有しない

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use paper_reader_shared::governance::check_share;
use paper_reader_shared::publish::{
    MAX_SHARE_NOTE_CHARS, MAX_SHARES_PER_USER, PublishKind, ShareDeleteQuery, SharePut,
    SharePutResponse, SharedEntry, SharesResponse,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};
use crate::read_later::{clean_authors, clean_text, valid_openable_base_id};

const MAX_TITLE_CHARS: usize = 500;
/// 一覧に出す最大件数
const LIST_LIMIT: i64 = 500;

type Row = (
    i64,
    String,
    String,
    String,
    String,
    String,
    i64,
    bool,
    i64,
    Option<String>,
    Option<i64>,
    bool,
    i64,
);

/// `GET /api/shares` — 全員に公開されているもの（取り消していないもの）と、自分のリンクだけの共有。新しい順。
pub async fn get_shares(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<SharesResponse>> {
    Ok(Json(SharesResponse {
        items: list(&state.db, user.id).await?,
    }))
}

pub async fn list(pool: &SqlitePool, uid: i64) -> sqlx::Result<Vec<SharedEntry>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT s.id, s.kind, s.ref_id, s.title, s.authors, s.note, s.owner_id, s.listed, s.created_at, u.name, s.expires_at, s.meta_only,
                (SELECT COUNT(*) FROM share_viewers v WHERE v.share_id = s.id)
         FROM shares s LEFT JOIN users u ON u.id = s.owner_id
         WHERE s.revoked_at IS NULL AND (s.owner_id = ?1 OR (s.listed = 1 AND (s.expires_at IS NULL OR s.expires_at > ?3) AND (
                 NOT EXISTS (SELECT 1 FROM share_groups sg WHERE sg.share_id = s.id)
                 OR EXISTS (SELECT 1 FROM share_groups sg
                            JOIN group_members gm ON gm.group_id = sg.group_id
                            WHERE sg.share_id = s.id AND gm.user_id = ?1))))
         ORDER BY s.created_at DESC, s.id DESC LIMIT ?2",
    )
    .bind(uid)
    .bind(LIST_LIMIT)
    .bind(now_secs())
    .fetch_all(pool)
    .await?;
    // 見せているグループの名前（#101）
    let group_rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT sg.share_id, g.name, g.id FROM share_groups sg JOIN groups g ON g.id = sg.group_id
         ORDER BY g.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(
            |(
                id,
                kind,
                ref_id,
                title,
                authors,
                note,
                owner_id,
                listed,
                created_at,
                owner,
                expires_at,
                meta_only,
                viewers,
            )| {
                Some(SharedEntry {
                    id,
                    kind: PublishKind::parse(&kind)?,
                    ref_id,
                    title,
                    authors: serde_json::from_str(&authors).unwrap_or_default(),
                    note,
                    owner: owner.unwrap_or_else(|| "（アカウント作成前）".into()),
                    mine: owner_id == uid,
                    listed,
                    created_at,
                    groups: group_rows
                        .iter()
                        .filter(|(sid, _, _)| *sid == id)
                        .map(|(_, n, _)| n.clone())
                        .collect(),
                    group_ids: group_rows
                        .iter()
                        .filter(|(sid, _, _)| *sid == id)
                        .map(|(_, _, g)| *g)
                        .collect(),
                    expires_at,
                    meta_only,
                    viewers: (owner_id == uid).then_some(viewers),
                })
            },
        )
        .collect())
}

/// `PUT /api/shares` — 公開する（同じものなら題名・ひとことを更新し、一覧に出すなら出す）。
pub async fn put_share(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<SharePut>, JsonRejection>,
) -> AppResult<Json<SharePutResponse>> {
    let req = json_body(body)?;
    crate::audit::note(share_label(&state.db, &req).await?);
    let id = publish_for(&state.db, &user, &req).await?;
    tracing::info!(user = %user.name, kind = req.kind.as_str(), listed = req.listed, "shared");
    Ok(Json(SharePutResponse { id }))
}

/// 操作の記録に残す、公開の内容。
async fn share_label(pool: &SqlitePool, req: &SharePut) -> sqlx::Result<String> {
    let mut names: Vec<String> = Vec::new();
    for g in &req.groups {
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM groups WHERE id = ?")
            .bind(g)
            .fetch_optional(pool)
            .await?;
        names.extend(name);
    }
    let scope = match (req.listed, names.is_empty()) {
        (false, _) => "リンクだけ".to_string(),
        (true, true) => "全員".to_string(),
        (true, false) => names.join("・"),
    };
    let title = if req.title.trim().is_empty() {
        &req.ref_id
    } else {
        &req.title
    };
    Ok(format!("{title}（範囲: {scope}）"))
}

/// 公開の行と見せる範囲を、1 つのトランザクションで書く（範囲の無い行は「全員に公開」なので、途中の状態を残さない）。
async fn publish_scoped(
    pool: &SqlitePool,
    uid: i64,
    req: &SharePut,
    groups: &[i64],
) -> AppResult<i64> {
    let note = clean_text(&req.note, MAX_SHARE_NOTE_CHARS);
    let authors = clean_authors(&req.authors);
    let (ref_id, title) = match req.kind {
        PublishKind::Paper => {
            let id = valid_openable_base_id(&req.ref_id)?.to_string();
            // サーバーが取ってきた論文なら、その題名を使う（別の題名を付けて公開できないように）
            let real: Option<String> = sqlx::query_scalar(
                "SELECT title FROM paper_cache WHERE (id = ? OR id LIKE ?) AND title <> '' ORDER BY id DESC LIMIT 1",
            )
            .bind(&id)
            .bind(format!("{id}v%"))
            .fetch_optional(pool)
            .await?;
            let title = clean_text(real.as_ref().unwrap_or(&req.title), MAX_TITLE_CHARS);
            if title.is_empty() {
                return Err(AppError::BadRequest("論文の題名がありません".into()));
            }
            (id, title)
        }
        PublishKind::Pdf => {
            let key = req.ref_id.trim().to_ascii_lowercase();
            if !paper_reader_shared::pdf::is_share_key(&key) {
                return Err(AppError::BadRequest("PDF の共有キーの形が違います".into()));
            }
            // 公開できるのは自分が持っている PDF だけ
            let own: Option<(String, Option<i64>)> = sqlx::query_as(
                "SELECT title, expires_at FROM pdf_docs WHERE user_id = ? AND sha256 = ?",
            )
            .bind(uid)
            .bind(&key)
            .fetch_optional(pool)
            .await?;
            let Some((own_title, expires)) = own else {
                return Err(AppError::NotFound(
                    "その PDF は自分の PDF にありません".into(),
                ));
            };
            if expires.is_some() {
                return Err(AppError::Forbidden(
                    "期限つきの共有で受け取った PDF は、ほかの人に共有できません".into(),
                ));
            }
            let title = Some(clean_text(&req.title, MAX_TITLE_CHARS))
                .filter(|t| !t.is_empty())
                .unwrap_or(own_title);
            (key, title)
        }
    };
    // 情報の区分と、範囲ごとの決まり
    let key = match req.kind {
        PublishKind::Paper => ref_id.clone(),
        PublishKind::Pdf => format!("pdf:{ref_id}"),
    };
    let level = crate::secrecy::effective(pool, uid, &key).await?;
    check_share(level, req.listed, !groups.is_empty()).map_err(AppError::BadRequest)?;
    let policy = crate::secrecy::policy_for(pool, groups).await?;
    if req.kind == PublishKind::Pdf && !req.listed && policy.meta_only {
        return Err(AppError::Forbidden(
            "このサーバーでは、PDF の中身を全員に渡す共有はできない決まりです。グループを選んで公開してください".into(),
        ));
    }
    let meta_only = req.meta_only || policy.meta_only;
    let expires_at = policy.days(req.days).map(|d| now_secs() + d * 86_400);
    let authors_json = serde_json::to_string(&authors).map_err(|e| AppError::Internal(e.into()))?;
    let mut tx = pool.begin().await?;
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM shares WHERE owner_id = ? AND kind = ? AND ref_id = ? AND revoked_at IS NULL",
    )
    .bind(uid)
    .bind(req.kind.as_str())
    .bind(&ref_id)
    .fetch_optional(&mut *tx)
    .await?;
    let id = if let Some(id) = existing {
        // リンクのコピー（listed = false）で、公開済みのものを一覧から外さない。ひとことは空なら残す
        sqlx::query(
            "UPDATE shares SET title = ?1, authors = CASE WHEN ?2 = '[]' THEN authors ELSE ?3 END,
                 note = CASE WHEN ?4 = '' THEN note ELSE ?5 END, listed = MAX(listed, ?6),
                 expires_at = CASE WHEN ?7 THEN ?8 ELSE expires_at END,
                 meta_only = CASE WHEN ?7 THEN ?9 ELSE meta_only END
             WHERE id = ?10",
        )
        .bind(&title)
        .bind(&authors_json)
        .bind(&authors_json)
        .bind(&note)
        .bind(&note)
        .bind(req.listed)
        // リンクのコピーでは、公開済みのものの期限を変えない
        .bind(req.listed)
        .bind(expires_at)
        .bind(meta_only)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        id
    } else {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM shares WHERE owner_id = ? AND revoked_at IS NULL",
        )
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
        if count >= MAX_SHARES_PER_USER {
            return Err(AppError::BadRequest(format!(
                "公開できるのは 1 人 {MAX_SHARES_PER_USER} 件までです。古いものを取り消してください"
            )));
        }
        sqlx::query_scalar(
            "INSERT INTO shares (owner_id, kind, ref_id, title, authors, note, listed, created_at, expires_at, meta_only)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(uid)
        .bind(req.kind.as_str())
        .bind(&ref_id)
        .bind(&title)
        .bind(&authors_json)
        .bind(&note)
        .bind(req.listed)
        .bind(now_secs())
        .bind(expires_at)
        .bind(meta_only)
        .fetch_one(&mut *tx)
        .await?
    };
    if req.listed {
        // 公開するとき: 範囲を選んだとおりにする（空なら全員）
        sqlx::query("DELETE FROM share_groups WHERE share_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for g in groups {
            sqlx::query("INSERT INTO share_groups (share_id, group_id) VALUES (?, ?)")
                .bind(id)
                .bind(g)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(id)
}

/// `DELETE /api/shares?id=` — 公開を取り消す（本人か管理者）。
pub async fn delete_share(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<ShareDeleteQuery>, QueryRejection>,
) -> AppResult<StatusCode> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("id を指定してください".into()))?;
    revoke(&state.db, &user, q.id).await?;
    tracing::info!(user = %user.name, id = q.id, "share revoked");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<()> {
    let owner: Option<i64> =
        sqlx::query_scalar("SELECT owner_id FROM shares WHERE id = ? AND revoked_at IS NULL")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let Some(owner) = owner else {
        // もう取り消してあっても結果は同じ
        return Ok(());
    };
    if owner != user.id && !user.admin {
        return Err(AppError::Forbidden(
            "取り消せるのは公開した本人とWebアプリのアドミンだけです".into(),
        ));
    }
    sqlx::query("UPDATE shares SET revoked_at = ?, revoked_by = ? WHERE id = ?")
        .bind(now_secs())
        .bind(user.id)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// PDF を取り込んでよいときの条件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfGrant {
    /// 中身を開ける期限（None は期限なし）
    pub expires_at: Option<i64>,
}

/// 共有の 1 行（持ち主・一覧に出すか・題名だけか・期限・グループを選んであるか・見る人が中身をもらえるグループにいるか）
type GrantRow = (i64, bool, bool, Option<i64>, bool, bool);

/// 共有キーの PDF を取り込んでよいか（取り消していない・期限内の・中身も渡す共有があるか、論文のサイトから取ってきた公開の PDF か）。
/// 範囲ごとの決まり・情報の区分は、公開したあとに厳しくなっていても効くよう、ここでも確かめる。
pub async fn pdf_grant(
    pool: &SqlitePool,
    key: &str,
    viewer: i64,
) -> sqlx::Result<Option<PdfGrant>> {
    let fetched: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pdf_docs WHERE sha256 = ? AND fetched = 1 AND expires_at IS NULL LIMIT 1",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?;
    if fetched.is_some() {
        return Ok(Some(PdfGrant { expires_at: None }));
    }
    // グループに公開した PDF は、そのグループのメンバーと公開した本人だけが取り込める（#101）
    let rows: Vec<GrantRow> = sqlx::query_as(
        "SELECT s.owner_id, s.listed, s.meta_only, s.expires_at,
                EXISTS (SELECT 1 FROM share_groups sg WHERE sg.share_id = s.id),
                EXISTS (SELECT 1 FROM share_groups sg
                        JOIN group_members gm ON gm.group_id = sg.group_id
                        JOIN groups g ON g.id = sg.group_id
                        WHERE sg.share_id = s.id AND gm.user_id = ?2 AND g.meta_only = 0)
         FROM shares s JOIN pdf_docs d ON d.user_id = s.owner_id AND d.sha256 = s.ref_id
         WHERE s.kind = 'pdf' AND s.ref_id = ?1 AND s.revoked_at IS NULL
           AND (s.expires_at IS NULL OR s.expires_at > ?3)",
    )
    .bind(key)
    .bind(viewer)
    .bind(now_secs())
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let everyone = crate::secrecy::everyone_policy(pool).await?;
    let level = crate::secrecy::effective(pool, viewer, &format!("pdf:{key}")).await?;
    let grants = rows
        .into_iter()
        .filter(|(owner, listed, meta_only, _, scoped, in_group)| {
            *owner == viewer
                || (!meta_only
                    && check_share(level, *listed, *scoped).is_ok()
                    && if *scoped {
                        *in_group
                    } else {
                        !everyone.meta_only
                    })
        })
        .map(|(_, _, _, expires_at, _, _)| expires_at);
    // いくつもあれば、いちばん長く開けるもの（期限なしがあれば期限なし）
    Ok(grants
        .reduce(|a, b| match (a, b) {
            (Some(a), Some(b)) => Some(a.max(b)),
            _ => None,
        })
        .map(|expires_at| PdfGrant { expires_at }))
}

/// 見ている人に見える共有のうち、これを開いたことを残す（公開した人が人数を見る）。
pub async fn record_viewer(
    pool: &SqlitePool,
    viewer: i64,
    kind: &str,
    ref_id: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO share_viewers (share_id, user_id, first_at)
         SELECT s.id, ?1, ?4 FROM shares s
         WHERE s.kind = ?2 AND s.ref_id = ?3 AND s.revoked_at IS NULL AND s.owner_id <> ?1
           AND (s.expires_at IS NULL OR s.expires_at > ?4)
           AND (NOT EXISTS (SELECT 1 FROM share_groups sg WHERE sg.share_id = s.id)
                OR EXISTS (SELECT 1 FROM share_groups sg
                           JOIN group_members gm ON gm.group_id = sg.group_id
                           WHERE sg.share_id = s.id AND gm.user_id = ?1))",
    )
    .bind(viewer)
    .bind(kind)
    .bind(ref_id)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) async fn pdf_importable(
    pool: &SqlitePool,
    key: &str,
    viewer: i64,
) -> sqlx::Result<bool> {
    Ok(pdf_grant(pool, key, viewer).await?.is_some())
}

/// 利用者 `user` として公開する（見せるグループは、入っているグループだけ選べる）。
pub async fn publish_for(pool: &SqlitePool, user: &CurrentUser, req: &SharePut) -> AppResult<i64> {
    // 入っていないグループには公開できない（リンクのコピーでは範囲を変えないので確かめない）
    let groups = if req.listed {
        crate::groups::check_scope(pool, user, &req.groups).await?
    } else {
        Vec::new()
    };
    publish_scoped(pool, user.id, req, &groups).await
}

/// テスト用: 範囲を選ばずに公開する。
#[cfg(test)]
pub(crate) async fn publish(pool: &SqlitePool, uid: i64, req: &SharePut) -> AppResult<i64> {
    publish_scoped(pool, uid, req, &[]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        crate::test_db::with_users(&[(1, "a", false), (2, "b", false), (3, "root", true)]).await
    }

    fn user(id: i64, admin: bool) -> CurrentUser {
        CurrentUser {
            id,
            name: format!("u{id}"),
            admin,
        }
    }

    fn paper(id: &str) -> SharePut {
        SharePut {
            kind: PublishKind::Paper,
            ref_id: id.into(),
            title: "T".into(),
            authors: vec!["X".into()],
            note: String::new(),
            listed: true,
            groups: vec![],
            days: None,
            meta_only: false,
        }
    }

    #[tokio::test]
    async fn publish_list_and_revoke() {
        let pool = pool().await;
        let id = publish(&pool, 1, &paper("1706.03762v5")).await.unwrap();
        // 同じ論文は 1 件にまとめる（版違いも）
        assert_eq!(publish(&pool, 1, &paper("1706.03762")).await.unwrap(), id);
        let seen_by_b = list(&pool, 2).await.unwrap();
        assert_eq!(seen_by_b.len(), 1);
        assert_eq!(seen_by_b[0].ref_id, "1706.03762");
        assert_eq!(seen_by_b[0].owner, "a");
        assert!(!seen_by_b[0].mine);
        assert!(publish(&pool, 1, &paper("../etc")).await.is_err());
        // 本人・管理者以外は取り消せない
        assert!(revoke(&pool, &user(2, false), id).await.is_err());
        revoke(&pool, &user(3, true), id).await.unwrap();
        assert!(list(&pool, 2).await.unwrap().is_empty());
        // 取り消した後にもう一度公開できる
        assert_ne!(publish(&pool, 1, &paper("1706.03762")).await.unwrap(), id);
    }

    #[tokio::test]
    async fn pdf_links_and_listing() {
        let pool = pool().await;
        let key = "a".repeat(64);
        sqlx::query(
            "INSERT INTO pdf_blobs (sha256, size, data, created_at) VALUES (?, 1, x'25', 0)",
        )
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched) VALUES (1, 'P', 'p.pdf', 1, ?, 0, 0)")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        // 共有していない PDF は取り込めない。持っていない PDF は公開できない
        assert!(!pdf_importable(&pool, &key, 2).await.unwrap());
        let mut put = SharePut {
            kind: PublishKind::Pdf,
            ref_id: key.clone(),
            title: String::new(),
            authors: vec![],
            note: String::new(),
            listed: false,
            groups: vec![],
            days: None,
            meta_only: false,
        };
        assert!(publish(&pool, 2, &put).await.is_err());
        // リンクだけの共有は、本人の一覧にだけ出る
        let id = publish(&pool, 1, &put).await.unwrap();
        assert!(pdf_importable(&pool, &key, 2).await.unwrap());
        assert!(list(&pool, 2).await.unwrap().is_empty());
        assert_eq!(list(&pool, 1).await.unwrap()[0].title, "P");
        // 公開すると全員の一覧に出る。リンクのコピーで一覧から外れない
        put.listed = true;
        assert_eq!(publish(&pool, 1, &put).await.unwrap(), id);
        put.listed = false;
        publish(&pool, 1, &put).await.unwrap();
        assert_eq!(list(&pool, 2).await.unwrap().len(), 1);
        revoke(&pool, &user(1, false), id).await.unwrap();
        assert!(!pdf_importable(&pool, &key, 2).await.unwrap());
    }

    async fn group_with(pool: &SqlitePool, name: &str, members: &[i64]) -> i64 {
        let g = crate::groups::create_group(pool, name, 3).await.unwrap();
        for m in members {
            crate::groups::set_member(pool, g, *m, paper_reader_shared::group::GroupRole::Member)
                .await
                .unwrap();
        }
        g
    }

    #[tokio::test]
    async fn group_scoped_shares_are_only_seen_by_members_and_the_owner() {
        let pool = pool().await;
        sqlx::query("INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (4, 'd', 'x', 0, 0)")
            .execute(&pool)
            .await
            .unwrap();
        let g = group_with(&pool, "G", &[1, 2]).await;
        let scoped = SharePut {
            groups: vec![g],
            ..paper("2301.00001")
        };
        publish_for(&pool, &user(1, false), &scoped).await.unwrap();
        publish_for(&pool, &user(1, false), &paper("2301.00002"))
            .await
            .unwrap();
        let ids = |v: Vec<SharedEntry>| v.into_iter().map(|e| e.ref_id).collect::<Vec<_>>();
        // 公開した本人と、入っているメンバー（b）は両方、入っていない d は全員向けだけ
        assert_eq!(ids(list(&pool, 1).await.unwrap()).len(), 2);
        assert_eq!(ids(list(&pool, 2).await.unwrap()).len(), 2);
        assert_eq!(ids(list(&pool, 4).await.unwrap()), vec!["2301.00002"]);
        let entry = list(&pool, 2)
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.ref_id == "2301.00001")
            .unwrap();
        assert_eq!(entry.groups, vec!["G"]);
        assert_eq!(entry.group_ids, vec![g]);
        // 公開し直して範囲を空にすると全員になる（本人が選んだとき）
        publish_for(&pool, &user(1, false), &paper("2301.00001"))
            .await
            .unwrap();
        assert_eq!(ids(list(&pool, 4).await.unwrap()).len(), 2);
    }

    #[tokio::test]
    async fn link_copies_never_change_the_scope() {
        let pool = pool().await;
        let g = group_with(&pool, "G", &[1]).await;
        publish_for(
            &pool,
            &user(1, false),
            &SharePut {
                groups: vec![g],
                ..paper("2301.00001")
            },
        )
        .await
        .unwrap();
        // リンクだけの共有（listed = false）で呼び直しても、範囲は広がらない
        publish_for(
            &pool,
            &user(1, false),
            &SharePut {
                listed: false,
                ..paper("2301.00001")
            },
        )
        .await
        .unwrap();
        assert!(list(&pool, 2).await.unwrap().is_empty());
        assert_eq!(list(&pool, 1).await.unwrap()[0].groups, vec!["G"]);
    }

    #[tokio::test]
    async fn you_can_only_share_to_groups_you_are_in() {
        let pool = pool().await;
        let mine = group_with(&pool, "mine", &[1]).await;
        let theirs = group_with(&pool, "theirs", &[2]).await;
        let put = |g: Vec<i64>| SharePut {
            groups: g,
            ..paper("2301.00001")
        };
        assert!(
            publish_for(&pool, &user(1, false), &put(vec![theirs]))
                .await
                .is_err()
        );
        assert!(
            publish_for(&pool, &user(1, false), &put(vec![mine, theirs]))
                .await
                .is_err()
        );
        assert!(
            publish_for(&pool, &user(1, false), &put(vec![mine]))
                .await
                .is_ok()
        );
        // Web アプリのアドミンは入っていなくても選べる
        assert!(
            publish_for(&pool, &user(3, true), &put(vec![theirs]))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn scoped_pdfs_can_only_be_imported_by_members() {
        let pool = pool().await;
        let key = "b".repeat(64);
        sqlx::query(
            "INSERT INTO pdf_blobs (sha256, size, data, created_at) VALUES (?, 1, x'25', 0)",
        )
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched) VALUES (1, 'P', 'p.pdf', 1, ?, 0, 0)")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        let g = group_with(&pool, "G", &[1, 2]).await;
        let put = SharePut {
            kind: PublishKind::Pdf,
            ref_id: key.clone(),
            title: String::new(),
            authors: vec![],
            note: String::new(),
            listed: true,
            groups: vec![g],
            days: None,
            meta_only: false,
        };
        publish_for(&pool, &user(1, false), &put).await.unwrap();
        assert!(pdf_importable(&pool, &key, 2).await.unwrap(), "メンバー");
        assert!(pdf_importable(&pool, &key, 1).await.unwrap(), "本人");
        assert!(
            !pdf_importable(&pool, &key, 3).await.unwrap(),
            "メンバーでない人"
        );
    }

    #[tokio::test]
    async fn a_failed_scope_leaves_nothing_published() {
        let pool = pool().await;
        let g = group_with(&pool, "g", &[1]).await;
        // 範囲の書き込みだけが失敗する状況
        sqlx::query(
            "CREATE TRIGGER fail_scope BEFORE INSERT ON share_groups BEGIN SELECT RAISE(ABORT, 'x'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut put = paper("1706.03762");
        put.groups = vec![g];
        assert!(publish_for(&pool, &user(1, false), &put).await.is_err());
        // 範囲の無い公開（= 全員に見える）が残らない
        assert!(list(&pool, 2).await.unwrap().is_empty());
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM shares")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    async fn own_pdf(pool: &SqlitePool, uid: i64) -> String {
        let key = "b".repeat(64);
        sqlx::query(
            "INSERT INTO pdf_blobs (sha256, size, data, created_at) VALUES (?, 1, x'25', 0)",
        )
        .bind(&key)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched) VALUES (?, 'P', 'p.pdf', 1, ?, 0, 0)")
            .bind(uid)
            .bind(&key)
            .execute(pool)
            .await
            .unwrap();
        key
    }

    fn pdf_put(key: &str) -> SharePut {
        SharePut {
            kind: PublishKind::Pdf,
            ref_id: key.into(),
            days: Some(7),
            ..paper(key)
        }
    }

    #[tokio::test]
    async fn expiring_share_gives_an_expiring_copy_that_cannot_be_passed_on() {
        let pool = pool().await;
        let key = own_pdf(&pool, 1).await;
        let id = publish(&pool, 1, &pdf_put(&key)).await.unwrap();
        let item = crate::pdfs::import_shared(&pool, 2, &key).await.unwrap();
        assert!(item.expires_at.unwrap() > now_secs() + 6 * 86_400);
        // 受け取った人は、また別の人には渡せない
        assert!(publish(&pool, 2, &pdf_put(&key)).await.is_err());
        // 開いた人の数は公開した本人にだけ見える
        assert_eq!(list(&pool, 1).await.unwrap()[0].viewers, Some(1));
        assert_eq!(list(&pool, 2).await.unwrap()[0].viewers, None);
        // 期限が過ぎると、ほかの人の一覧から消え、新しくは取り込めない
        sqlx::query("UPDATE shares SET expires_at = 1 WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(list(&pool, 2).await.unwrap().is_empty());
        assert!(pdf_grant(&pool, &key, 3).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn meta_only_policy_hides_the_pdf_even_after_publishing() {
        let pool = pool().await;
        let key = own_pdf(&pool, 1).await;
        let g = group_with(&pool, "G", &[1, 2]).await;
        let mut put = pdf_put(&key);
        put.groups = vec![g];
        publish_for(&pool, &user(1, false), &put).await.unwrap();
        assert!(pdf_grant(&pool, &key, 2).await.unwrap().is_some());
        // 公開したあとにグループの決まりを「題名だけ」にしても効く
        sqlx::query("UPDATE groups SET meta_only = 1 WHERE id = ?")
            .bind(g)
            .execute(&pool)
            .await
            .unwrap();
        assert!(pdf_grant(&pool, &key, 2).await.unwrap().is_none());
        assert_eq!(list(&pool, 2).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn raising_secrecy_revokes_shares_it_forbids() {
        use paper_reader_shared::governance::Secrecy;
        let pool = pool().await;
        let key = own_pdf(&pool, 1).await;
        publish(&pool, 1, &pdf_put(&key)).await.unwrap();
        let s = crate::secrecy::set(&pool, 1, &format!("pdf:{key}"), Some(Secrecy::Confidential))
            .await
            .unwrap();
        assert_eq!(s.revoked, 1);
        assert!(publish(&pool, 1, &pdf_put(&key)).await.is_err());
        // 同じ PDF を持つほかの人にも、厳しいほうが効く
        assert_eq!(
            crate::secrecy::effective(&pool, 2, &format!("pdf:{key}"))
                .await
                .unwrap(),
            Some(Secrecy::Confidential)
        );
        let g = group_with(&pool, "H", &[1, 2]).await;
        let mut put = pdf_put(&key);
        put.groups = vec![g];
        publish_for(&pool, &user(1, false), &put).await.unwrap();
        assert!(pdf_grant(&pool, &key, 2).await.unwrap().is_some());
        assert!(pdf_grant(&pool, &key, 3).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_shared_paper_shows_its_real_title() {
        let pool = pool().await;
        sqlx::query("INSERT INTO paper_cache (id, title, source_url, html, fetched_at) VALUES ('1706.03762v5', 'Real Title', 'u', '', 0)")
            .execute(&pool)
            .await
            .unwrap();
        publish(&pool, 1, &paper("1706.03762")).await.unwrap();
        assert_eq!(list(&pool, 2).await.unwrap()[0].title, "Real Title");
    }
}
