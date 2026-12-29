//! 新着のお知らせ（`/api/watches`）: 週に 1 回（月曜 7 時）、登録した言葉で arXiv の新しい論文を探す。
//!
//! - 見つけた論文は画面に出し、Webhook があれば Teams にも送る（宛先は Microsoft のホストだけ。リダイレクトは追わない）
//! - Webhook の URL は鍵と同じ扱いなので、ISSUE_TOKEN_KEY で暗号化して置き、画面・ログに出さない
//! - 届け先（#128）は、自分（と自分の Sheaf）・選んだグループ・全体。届いた人は自分の未読を持ち、止められる
//! - 送るのは登録した名前と、見つけた論文の題名・URL だけ

use std::time::Duration;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::SearchItem;
use paper_reader_shared::watch::{
    MAX_NEW_ITEMS, MAX_WATCHES, Watch, WatchItem, WatchMute, WatchPut, WatchesResponse,
    clean_watch, is_teams_webhook, last_monday, teams_card,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::{CurrentUser, hex, unhex};
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};

/// 確かめる間隔（予定の時刻を過ぎたものだけを探す）
const TICK: Duration = Duration::from_secs(10 * 60);
/// この日数より前に出た論文は、初めて見つけても知らせない
const FRESH_DAYS: i64 = 14;
/// 見つけた論文を残す数（1 つの登録ごと）
const KEEP_ITEMS: i64 = 200;

fn aad(user_id: i64) -> String {
    format!("paper-reader-watch-webhook:{user_id}")
}

fn seal(state: &AppState, user_id: i64, url: &str) -> AppResult<String> {
    if url.is_empty() {
        return Ok(String::new());
    }
    let (nonce, sealed) = crate::issues::cipher(state)?.seal(url, &aad(user_id))?;
    Ok(format!("{}:{}", hex(&nonce), hex(&sealed)))
}

fn open(state: &AppState, user_id: i64, stored: &str) -> Option<String> {
    let (nonce, sealed) = stored.split_once(':')?;
    crate::issues::cipher(state)
        .ok()?
        .open(&unhex(nonce)?, &unhex(sealed)?, &aad(user_id))
        .map(|s| s.expose().to_string())
}

/// 自分に届くお知らせか（作った人は別に扱う。`?1` は利用者）。
const REACHES: &str = "w.user_id <> ?1 AND w.shared <> 0 AND (
    NOT EXISTS (SELECT 1 FROM watch_groups g WHERE g.watch_id = w.id)
    OR EXISTS (SELECT 1 FROM watch_groups g JOIN group_members m ON m.group_id = g.group_id
               WHERE g.watch_id = w.id AND m.user_id = ?1))";

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    user_id: i64,
    owner: String,
    name: String,
    queries: String,
    webhook: String,
    checked_at: i64,
    last_error: String,
    sheaf_id: i64,
    shared: bool,
    seen_at: i64,
    muted: bool,
}

/// 自分のお知らせと、自分に届くお知らせ（自分のものが先）。
pub(crate) async fn list(pool: &SqlitePool, user_id: i64) -> sqlx::Result<WatchesResponse> {
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT w.id, w.user_id, COALESCE(u.name, '') AS owner, w.name, w.queries, w.webhook, w.checked_at,
                w.last_error, w.sheaf_id, w.shared, COALESCE(r.seen_at, 0) AS seen_at, COALESCE(r.muted, 0) AS muted
         FROM watches w LEFT JOIN users u ON u.id = w.user_id
              LEFT JOIN watch_reads r ON r.watch_id = w.id AND r.user_id = ?1
         WHERE w.user_id = ?1 OR ({REACHES})
         ORDER BY (w.user_id <> ?1), w.id"
    )))
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut watches = Vec::new();
    for r in rows {
        let mine = r.user_id == user_id;
        let muted = !mine && r.muted;
        let items: Vec<(String, i64, bool)> = if muted {
            Vec::new()
        } else {
            sqlx::query_as(
                "SELECT json, found_at, seen FROM watch_items WHERE watch_id = ? ORDER BY found_at DESC, paper_id DESC",
            )
            .bind(r.id)
            .fetch_all(pool)
            .await?
        };
        let groups: Vec<i64> = if mine {
            sqlx::query_scalar(
                "SELECT group_id FROM watch_groups WHERE watch_id = ? ORDER BY group_id",
            )
            .bind(r.id)
            .fetch_all(pool)
            .await?
        } else {
            Vec::new()
        };
        watches.push(Watch {
            id: r.id,
            name: r.name,
            queries: serde_json::from_str(&r.queries).unwrap_or_default(),
            // 作った人の Teams・Sheaf・失敗の理由は、届いた人には見せない
            teams: mine && !r.webhook.is_empty(),
            checked_at: r.checked_at,
            last_error: if mine { r.last_error } else { String::new() },
            sheaf_id: if mine { r.sheaf_id } else { 0 },
            mine,
            owner: r.owner,
            shared: r.shared,
            groups,
            muted,
            items: items
                .into_iter()
                .filter_map(|(j, found_at, seen)| {
                    Some(WatchItem {
                        item: serde_json::from_str(&j).ok()?,
                        found_at,
                        seen: if mine { seen } else { found_at <= r.seen_at },
                    })
                })
                .collect(),
        });
    }
    Ok(WatchesResponse { watches })
}

/// 届け先を変える（作った人が自分のものにだけ呼ぶ）。
async fn set_scope(pool: &SqlitePool, user: &CurrentUser, id: i64, w: &WatchPut) -> AppResult<()> {
    let groups = crate::groups::check_scope(pool, user, &w.groups).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE watches SET shared = ? WHERE id = ? AND user_id = ?")
        .bind(w.shared)
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM watch_groups WHERE watch_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for g in groups.iter().filter(|_| w.shared) {
        sqlx::query("INSERT INTO watch_groups (watch_id, group_id) VALUES (?, ?)")
            .bind(id)
            .bind(g)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// 今あるものを全部見たことにする（自分のものと、届いたもの）。
async fn mark_seen(pool: &SqlitePool, user_id: i64, now: i64) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE watch_items SET seen = 1 WHERE user_id = ? AND seen = 0")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO watch_reads (watch_id, user_id, seen_at)
         SELECT w.id, ?1, ?2 FROM watches w WHERE {REACHES}
         ON CONFLICT (watch_id, user_id) DO UPDATE SET seen_at = excluded.seen_at"
    )))
    .bind(user_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// 届いたお知らせを止める・また受け取る（自分にだけ効く）。
async fn set_muted(pool: &SqlitePool, user_id: i64, id: i64, muted: bool) -> AppResult<()> {
    let n = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO watch_reads (watch_id, user_id, muted)
         SELECT w.id, ?1, ?2 FROM watches w WHERE w.id = ?3 AND {REACHES}
         ON CONFLICT (watch_id, user_id) DO UPDATE SET muted = excluded.muted"
    )))
    .bind(user_id)
    .bind(muted)
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("そのお知らせはありません".into()));
    }
    Ok(())
}

/// `PUT /api/watches/{id}/mute`
pub async fn put_mute(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<WatchMute>, JsonRejection>,
) -> AppResult<Json<WatchesResponse>> {
    set_muted(&state.db, user.id, id, json_body(body)?.muted).await?;
    Ok(Json(list(&state.db, user.id).await?))
}

/// `GET /api/watches`
pub async fn get_watches(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<WatchesResponse>> {
    Ok(Json(list(&state.db, user.id).await?))
}

/// `POST /api/watches` — 登録して、すぐに 1 回探す。
pub async fn post_watch(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<WatchPut>, JsonRejection>,
) -> AppResult<Json<WatchesResponse>> {
    let w = clean_watch(&json_body(body)?).map_err(AppError::BadRequest)?;
    own_sheaf(&state.db, user.id, w.sheaf_id).await?;
    crate::groups::check_scope(&state.db, &user, &w.groups).await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM watches WHERE user_id = ?")
        .bind(user.id)
        .fetch_one(&state.db)
        .await?;
    if n >= MAX_WATCHES {
        return Err(AppError::BadRequest(format!(
            "お知らせは {MAX_WATCHES} 個までです"
        )));
    }
    let queries = serde_json::to_string(&w.queries).map_err(|e| AppError::Internal(e.into()))?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO watches (user_id, name, queries, webhook, created_at, sheaf_id) VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(user.id)
    .bind(&w.name)
    .bind(queries)
    .bind(seal(&state, user.id, w.webhook.as_deref().unwrap_or(""))?)
    .bind(now_secs())
    .bind(w.sheaf_id)
    .fetch_one(&state.db)
    .await?;
    set_scope(&state.db, &user, id, &w).await?;
    check(&state, id).await?;
    Ok(Json(list(&state.db, user.id).await?))
}

/// `PUT /api/watches/{id}`
pub async fn put_watch(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<WatchPut>, JsonRejection>,
) -> AppResult<Json<WatchesResponse>> {
    let w = clean_watch(&json_body(body)?).map_err(AppError::BadRequest)?;
    own(&state.db, user.id, id).await?;
    own_sheaf(&state.db, user.id, w.sheaf_id).await?;
    crate::groups::check_scope(&state.db, &user, &w.groups).await?;
    let queries = serde_json::to_string(&w.queries).map_err(|e| AppError::Internal(e.into()))?;
    let webhook = match &w.webhook {
        Some(u) => Some(seal(&state, user.id, u)?),
        None => None,
    };
    sqlx::query(
        "UPDATE watches SET name = ?, queries = ?, webhook = COALESCE(?, webhook), sheaf_id = ? WHERE id = ?",
    )
    .bind(&w.name)
    .bind(queries)
    .bind(webhook)
    .bind(w.sheaf_id)
    .bind(id)
    .execute(&state.db)
    .await?;
    set_scope(&state.db, &user, id, &w).await?;
    Ok(Json(list(&state.db, user.id).await?))
}

/// 結びつける Sheaf が自分のものか（0 は「無し」）。
async fn own_sheaf(pool: &SqlitePool, user_id: i64, sheaf: i64) -> AppResult<()> {
    if sheaf == 0 {
        return Ok(());
    }
    let mut conn = pool.acquire().await?;
    crate::sheaves::check_owner(&mut conn, user_id, sheaf).await
}

async fn own(pool: &SqlitePool, user_id: i64, id: i64) -> AppResult<()> {
    let ok: Option<i64> = sqlx::query_scalar("SELECT 1 FROM watches WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    ok.map(|_| ())
        .ok_or_else(|| AppError::NotFound("そのお知らせはありません".into()))
}

/// `DELETE /api/watches/{id}`
pub async fn delete_watch(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    own(&state.db, user.id, id).await?;
    let mut tx = state.db.begin().await?;
    for sql in [
        "DELETE FROM watch_items WHERE watch_id = ?",
        "DELETE FROM watch_groups WHERE watch_id = ?",
        "DELETE FROM watch_reads WHERE watch_id = ?",
        "DELETE FROM watches WHERE id = ?",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/watches/{id}/check` — 今すぐ探す。
pub async fn post_check(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<WatchesResponse>> {
    own(&state.db, user.id, id).await?;
    check(&state, id).await?;
    Ok(Json(list(&state.db, user.id).await?))
}

/// `POST /api/watches/seen` — 見つけた論文を全部見たことにする。
pub async fn post_seen(State(state): State<AppState>, user: CurrentUser) -> AppResult<StatusCode> {
    mark_seen(&state.db, user.id, now_secs()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 投稿日（YYYY-MM-DD）が `since`（日番号）以後か。読めなければ新しいとみなさない。
fn is_fresh(published: &str, since: i64) -> bool {
    published.len() >= 10 && published[..10] >= *paper_reader_shared::dashboard::day_label(since)
}

/// 見つけた論文のうち、まだ知らせていないものを残して返す。
async fn store_new(
    pool: &SqlitePool,
    watch_id: i64,
    user_id: i64,
    items: Vec<SearchItem>,
    now: i64,
) -> AppResult<Vec<SearchItem>> {
    let mut out = Vec::new();
    for i in items {
        if out.len() >= MAX_NEW_ITEMS {
            break;
        }
        let json = serde_json::to_string(&i).map_err(|e| AppError::Internal(e.into()))?;
        let added = sqlx::query(
            "INSERT OR IGNORE INTO watch_items (watch_id, user_id, paper_id, json, found_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(watch_id)
        .bind(user_id)
        .bind(&i.id)
        .bind(json)
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
        if added > 0 {
            out.push(i);
        }
    }
    sqlx::query(
        "DELETE FROM watch_items WHERE watch_id = ?1 AND paper_id NOT IN
           (SELECT paper_id FROM watch_items WHERE watch_id = ?1 ORDER BY found_at DESC, paper_id DESC LIMIT ?2)",
    )
    .bind(watch_id)
    .bind(KEEP_ITEMS)
    .execute(pool)
    .await?;
    Ok(out)
}

/// 1 つの登録を探す。失敗は登録に残し、次の週まで待たずに次の回でやり直す（確かめた時刻を進めない）。
async fn check(state: &AppState, id: i64) -> AppResult<()> {
    let row: Option<(i64, String, String, String)> =
        sqlx::query_as("SELECT user_id, name, queries, webhook FROM watches WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some((user_id, name, queries, webhook)) = row else {
        return Ok(());
    };
    let queries: Vec<String> = serde_json::from_str(&queries).unwrap_or_default();
    let now = now_secs();
    let since = paper_reader_shared::dashboard::day_of(now) - FRESH_DAYS;
    let mut found: Vec<SearchItem> = Vec::new();
    let mut error = String::new();
    for q in queries.iter().filter(|q| q.is_ascii()) {
        match state.searcher.newest(&state.search_http, q).await {
            Ok(items) => {
                for i in items {
                    if is_fresh(&i.published, since) && !found.iter().any(|f| f.id == i.id) {
                        found.push(i);
                    }
                }
            }
            Err(e) => error = e.to_string(),
        }
    }
    let new = store_new(&state.db, id, user_id, found, now).await?;
    if !new.is_empty() && !webhook.is_empty() {
        let sent = match open(state, user_id, &webhook) {
            Some(url) => notify(state, &url, &name, &new).await,
            None => Err("Teams の URL を読めません。登録し直してください".into()),
        };
        if let Err(e) = sent {
            error = e;
        }
    }
    // 探せなかったときは時刻を進めない（次の回でやり直す）。ただし続けて叩かないよう、間は TICK で空く
    let checked_at = if error.is_empty() || !new.is_empty() {
        now
    } else {
        0
    };
    sqlx::query(
        "UPDATE watches SET checked_at = CASE WHEN ?1 = 0 THEN checked_at ELSE ?1 END, last_error = ?2 WHERE id = ?3",
    )
    .bind(checked_at)
    .bind(&error)
    .bind(id)
    .execute(&state.db)
    .await?;
    tracing::info!(id, new = new.len(), ok = error.is_empty(), "watch checked");
    Ok(())
}

async fn notify(
    state: &AppState,
    url: &str,
    name: &str,
    items: &[SearchItem],
) -> Result<(), String> {
    if !is_teams_webhook(url) {
        return Err("Teams の URL が正しくありません".into());
    }
    // リダイレクトを追わないクライアントを使う。URL は秘密なのでエラーに出さない
    let resp = state
        .openalex_http
        .post(url)
        .json(&teams_card(name, items))
        .send()
        .await
        .map_err(|_| "Teams に接続できませんでした".to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "Teams が受け付けませんでした（HTTP {}）",
            resp.status().as_u16()
        ))
    }
}

/// 予定の時刻を過ぎた登録を、順に探す。
pub fn spawn_scheduler(state: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            let due: Result<Vec<i64>, _> = sqlx::query_scalar(
                "SELECT id FROM watches WHERE checked_at < ? ORDER BY checked_at, id",
            )
            .bind(last_monday(now_secs()))
            .fetch_all(&state.db)
            .await;
            match due {
                Ok(ids) => {
                    for id in ids {
                        if let Err(e) = check(&state, id).await {
                            tracing::warn!(error = %e, id, "watch failed");
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "failed to list watches"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> SearchItem {
        SearchItem {
            id: id.into(),
            title: id.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn each_paper_is_reported_once() {
        let pool = crate::test_db::with_users(&[(1, "a", false)]).await;
        let a = store_new(
            &pool,
            1,
            1,
            vec![item("2401.00001"), item("2401.00002")],
            10,
        )
        .await
        .unwrap();
        assert_eq!(a.len(), 2);
        let b = store_new(
            &pool,
            1,
            1,
            vec![item("2401.00002"), item("2401.00003")],
            20,
        )
        .await
        .unwrap();
        assert_eq!(
            b.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["2401.00003"]
        );
    }

    use paper_reader_shared::group::GroupRole;

    async fn shared_pool() -> (SqlitePool, i64) {
        let pool = crate::groups::tests::pool().await;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO watches (user_id, name, queries, webhook, created_at, sheaf_id, last_error)
             VALUES (1, '電池', '[\"battery\"]', 'secret', 1, 7, '前の失敗') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        store_new(&pool, id, 1, vec![item("2401.00001")], 10)
            .await
            .unwrap();
        (pool, id)
    }

    fn put(shared: bool, groups: &[i64]) -> WatchPut {
        WatchPut {
            shared,
            groups: groups.to_vec(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_watch_reaches_only_the_chosen_people() {
        use crate::groups::tests::user;
        let (pool, id) = shared_pool().await;
        assert!(list(&pool, 2).await.unwrap().watches.is_empty());
        // 全体
        set_scope(&pool, &user(1, true), id, &put(true, &[]))
            .await
            .unwrap();
        let got = &list(&pool, 2).await.unwrap().watches[0];
        assert!(!got.mine && got.owner == "alice" && got.items.len() == 1);
        // 持ち主の Sheaf・Teams・失敗の理由は、受け取る人に見せない
        assert!(got.sheaf_id == 0 && !got.teams && got.last_error.is_empty());
        // グループだけ
        let group = crate::groups::create_group(&pool, "電池班", 4)
            .await
            .unwrap();
        for member in [1, 2] {
            crate::groups::set_member(&pool, group, member, GroupRole::Member)
                .await
                .unwrap();
        }
        set_scope(&pool, &user(1, true), id, &put(true, &[group]))
            .await
            .unwrap();
        assert_eq!(list(&pool, 2).await.unwrap().watches.len(), 1);
        assert!(list(&pool, 3).await.unwrap().watches.is_empty());
        // グループが無くなっても、全員には広がらない
        crate::groups::delete_group(&pool, group, 4).await.unwrap();
        assert!(list(&pool, 3).await.unwrap().watches.is_empty());
        assert!(!list(&pool, 1).await.unwrap().watches[0].shared);
    }

    #[tokio::test]
    async fn each_reader_has_their_own_unread_and_can_stop() {
        use crate::groups::tests::user;
        let (pool, id) = shared_pool().await;
        set_scope(&pool, &user(1, true), id, &put(true, &[]))
            .await
            .unwrap();
        mark_seen(&pool, 2, 20).await.unwrap();
        assert_eq!(list(&pool, 2).await.unwrap().unseen(), 0);
        assert_eq!(list(&pool, 1).await.unwrap().unseen(), 1);
        assert_eq!(list(&pool, 3).await.unwrap().unseen(), 1);
        // 見たあとに届いたものは、また未読になる
        store_new(&pool, id, 1, vec![item("2401.00002")], 30)
            .await
            .unwrap();
        assert_eq!(list(&pool, 2).await.unwrap().unseen(), 1);
        set_muted(&pool, 2, id, true).await.unwrap();
        let w = &list(&pool, 2).await.unwrap().watches[0];
        assert!(w.muted && w.items.is_empty());
        set_muted(&pool, 2, id, false).await.unwrap();
        assert_eq!(list(&pool, 2).await.unwrap().watches[0].items.len(), 2);
        // 届いていないお知らせは止められない（あるかどうかも分からない）
        set_scope(&pool, &user(1, true), id, &put(false, &[]))
            .await
            .unwrap();
        assert!(set_muted(&pool, 2, id, true).await.is_err());
    }

    #[test]
    fn old_papers_are_not_new() {
        let day = paper_reader_shared::dashboard::day_of(1_798_408_800);
        assert!(is_fresh("2026-12-27", day - FRESH_DAYS));
        assert!(!is_fresh("2026-11-01", day - FRESH_DAYS));
        assert!(!is_fresh("", day));
    }
}
