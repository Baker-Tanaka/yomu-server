//! 管理者のダッシュボード（#83）: `GET /api/dashboard`（管理者だけ）。
//!
//! - アクセス数: ログインしている利用者の API の要求を [`AccessCounter`] にためて、[`FLUSH_EVERY`] ごとに
//!   `user_access` へまとめて足す（要求のたびに DB へ書かない）。ダッシュボードを開いたときもその場で書く
//! - 使用量: DB のファイルの大きさ（ページ数 × ページの大きさ）・空き・WAL と、テーブルごとの行数とバイト数（dbstat）

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use paper_reader_shared::dashboard::{
    ACCESS_KEEP_DAYS, AccessDay, DashboardResponse, StorageUsage, TableUsage, UserAccess, day_of,
    summarize,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::AppResult;

/// ためたアクセス数を DB に書く間隔
pub const FLUSH_EVERY: Duration = Duration::from_secs(60);

/// まだ DB に書いていないアクセス数（利用者・日 → 要求の数・開いた回数）。
#[derive(Default)]
pub struct AccessCounter {
    pending: Mutex<HashMap<(i64, i64), (u64, u64)>>,
}

impl AccessCounter {
    /// 要求を 1 つ数える。`open` はアプリを開いたとき（`/api/auth/me`）。
    pub fn record(&self, user_id: i64, day: i64, open: bool) {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let entry = pending.entry((user_id, day)).or_default();
        entry.0 += 1;
        entry.1 += u64::from(open);
    }

    /// ためた分を取り出す（取り出した分は消える）。
    pub fn take(&self) -> Vec<AccessDay> {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut *pending)
            .into_iter()
            .map(|((user_id, day), (requests, opens))| AccessDay {
                user_id,
                day,
                requests,
                opens,
            })
            .collect()
    }

    /// 書けなかった分を戻す（次の flush でもう一度書く）。
    fn restore(&self, days: &[AccessDay]) {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        for d in days {
            let entry = pending.entry((d.user_id, d.day)).or_default();
            entry.0 += d.requests;
            entry.1 += d.opens;
        }
    }
}

/// ためたアクセス数を DB に足し、古い日の記録を消す。
pub async fn flush(pool: &SqlitePool, counter: &AccessCounter, today: i64) -> sqlx::Result<()> {
    let days = counter.take();
    if let Err(e) = write_days(pool, &days, today).await {
        counter.restore(&days);
        return Err(e);
    }
    Ok(())
}

async fn write_days(pool: &SqlitePool, days: &[AccessDay], today: i64) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    for d in days {
        sqlx::query(
            "INSERT INTO user_access (user_id, day, requests, opens) VALUES (?, ?, ?, ?)
             ON CONFLICT (user_id, day) DO UPDATE SET
               requests = requests + excluded.requests, opens = opens + excluded.opens",
        )
        .bind(d.user_id)
        .bind(d.day)
        .bind(d.requests as i64)
        .bind(d.opens as i64)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("DELETE FROM user_access WHERE day <= ?")
        .bind(today - ACCESS_KEEP_DAYS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// [`FLUSH_EVERY`] ごとに [`flush`] する（失敗はログに出して続ける）。
pub fn spawn_flusher(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(FLUSH_EVERY);
        loop {
            tick.tick().await;
            if let Err(e) = flush(&state.db, &state.access, day_of(now_secs())).await {
                tracing::warn!("アクセス数を書けませんでした: {e}");
            }
        }
    });
}

/// `GET /api/dashboard`（管理者だけ）
pub async fn get_dashboard(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<DashboardResponse>> {
    user.require_admin()?;
    let today = day_of(now_secs());
    flush(&state.db, &state.access, today).await?;
    Ok(Json(load(&state.db, today).await?))
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// ダッシュボードの中身（アクセス数と使用量）。
async fn load(pool: &SqlitePool, today: i64) -> sqlx::Result<DashboardResponse> {
    let users: Vec<(i64, String, bool)> =
        sqlx::query_as("SELECT id, name, is_admin <> 0 FROM users ORDER BY id")
            .fetch_all(pool)
            .await?;
    let rows: Vec<(i64, i64, i64, i64)> =
        sqlx::query_as("SELECT user_id, day, requests, opens FROM user_access")
            .fetch_all(pool)
            .await?;
    let days: Vec<AccessDay> = rows
        .into_iter()
        .map(|(user_id, day, requests, opens)| AccessDay {
            user_id,
            day,
            requests: requests.max(0) as u64,
            opens: opens.max(0) as u64,
        })
        .collect();
    let users = users
        .into_iter()
        .map(|(user_id, name, admin)| UserAccess {
            user_id,
            name,
            admin,
            ..Default::default()
        })
        .collect();
    Ok(DashboardResponse {
        today,
        since_day: days.iter().map(|d| d.day).min(),
        users: summarize(users, &days, today),
        storage: storage(pool).await?,
    })
}

/// DB とテーブルごとの使用量。
async fn storage(pool: &SqlitePool) -> sqlx::Result<StorageUsage> {
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size")
        .fetch_one(pool)
        .await?;
    let pages: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(pool)
        .await?;
    let free: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(pool)
        .await?;
    // テーブル名は DB の中の一覧から取る（外からの値は入らない）
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table'
         AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_sqlx%' ORDER BY name",
    )
    .fetch_all(pool)
    .await?;
    let sizes = table_bytes(pool).await;
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM \"{}\"",
            name.replace('"', "\"\"")
        )))
        .fetch_one(pool)
        .await?;
        let bytes = sizes.as_ref().map(|s| s.get(&name).copied().unwrap_or(0));
        tables.push(TableUsage { name, rows, bytes });
    }
    tables.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| b.rows.cmp(&a.rows))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(StorageUsage {
        db_bytes: page_size * pages,
        free_bytes: page_size * free,
        wal_bytes: wal_bytes(pool).await,
        tables,
    })
}

/// テーブルごとのバイト数（索引の分も足す）。SQLite に dbstat が無ければ None。
async fn table_bytes(pool: &SqlitePool) -> Option<HashMap<String, i64>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT m.tbl_name, SUM(s.pgsize) FROM dbstat s
         JOIN sqlite_master m ON m.name = s.name GROUP BY m.tbl_name",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| tracing::debug!("dbstat を使えません: {e}"))
    .ok()?;
    Some(rows.into_iter().collect())
}

/// WAL のファイルの大きさ（メモリ上の DB や、ファイルが無いときは 0）。
async fn wal_bytes(pool: &SqlitePool) -> i64 {
    let file: Option<String> =
        sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main'")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    match file.filter(|f| !f.is_empty()) {
        Some(f) => tokio::fs::metadata(format!("{f}-wal"))
            .await
            .map(|m| m.len() as i64)
            .unwrap_or(0),
        None => 0,
    }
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
        for (id, name, admin) in [(1, "alice", true), (2, "bob", false)] {
            sqlx::query(
                "INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (?, ?, 'x', ?, 0)",
            )
            .bind(id)
            .bind(name)
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool
    }

    #[test]
    fn counter_groups_by_user_and_day_and_empties_on_take() {
        let c = AccessCounter::default();
        c.record(1, 10, true);
        c.record(1, 10, false);
        c.record(1, 11, false);
        c.record(2, 10, false);
        let mut got = c.take();
        got.sort_by_key(|d| (d.user_id, d.day));
        assert_eq!(
            got,
            vec![
                AccessDay {
                    user_id: 1,
                    day: 10,
                    requests: 2,
                    opens: 1
                },
                AccessDay {
                    user_id: 1,
                    day: 11,
                    requests: 1,
                    opens: 0
                },
                AccessDay {
                    user_id: 2,
                    day: 10,
                    requests: 1,
                    opens: 0
                },
            ]
        );
        assert!(c.take().is_empty());
    }

    #[tokio::test]
    async fn flush_adds_to_existing_counts() {
        let pool = pool().await;
        let c = AccessCounter::default();
        c.record(1, 100, true);
        flush(&pool, &c, 100).await.unwrap();
        c.record(1, 100, false);
        c.record(1, 100, false);
        flush(&pool, &c, 100).await.unwrap();
        let row: (i64, i64) = sqlx::query_as(
            "SELECT requests, opens FROM user_access WHERE user_id = 1 AND day = 100",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row, (3, 1));
    }

    #[tokio::test]
    async fn flush_prunes_days_older_than_the_keep_window() {
        let pool = pool().await;
        let c = AccessCounter::default();
        let today = 1000;
        c.record(1, today - ACCESS_KEEP_DAYS, false);
        c.record(1, today - ACCESS_KEEP_DAYS + 1, false);
        flush(&pool, &c, today).await.unwrap();
        let days: Vec<i64> = sqlx::query_scalar("SELECT day FROM user_access ORDER BY day")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(days, vec![today - ACCESS_KEEP_DAYS + 1]);
    }

    #[tokio::test]
    async fn load_summarizes_access_per_user() {
        let pool = pool().await;
        let c = AccessCounter::default();
        for _ in 0..3 {
            c.record(2, 50, false);
        }
        c.record(1, 45, true);
        flush(&pool, &c, 50).await.unwrap();
        let d = load(&pool, 50).await.unwrap();
        assert_eq!(d.today, 50);
        assert_eq!(d.since_day, Some(45));
        let names: Vec<&str> = d.users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, vec!["bob", "alice"]);
        assert_eq!(d.users[0].today, 3);
        assert!(d.users[1].admin);
        assert_eq!(d.users[1].opens_30_days, 1);
    }

    #[tokio::test]
    async fn storage_lists_tables_with_rows_and_sizes() {
        let pool = pool().await;
        let s = storage(&pool).await.unwrap();
        assert!(s.db_bytes > 0);
        assert!(s.free_bytes >= 0);
        let users = s.tables.iter().find(|t| t.name == "users").unwrap();
        assert_eq!(users.rows, 2);
        assert!(
            users.bytes.is_some_and(|b| b > 0),
            "dbstat でバイト数を数える"
        );
        // 大きい順
        let sizes: Vec<i64> = s.tables.iter().map(|t| t.bytes.unwrap_or(0)).collect();
        assert!(sizes.windows(2).all(|w| w[0] >= w[1]));
        // sqlx の管理用のテーブルは出さない
        assert!(s.tables.iter().all(|t| !t.name.starts_with("_sqlx")));
    }
}
