//! テスト用の DB（メモリ上に、本番と同じ migrations を当てる）。

use sqlx::SqlitePool;
use sqlx::sqlite::SqlitePoolOptions;

/// 利用者のいない DB。
pub async fn empty() -> SqlitePool {
    // 接続ごとに別の :memory: になるので 1 本にする
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    pool
}

/// 利用者（番号・名前・アドミンか）のいる DB。
pub async fn with_users(users: &[(i64, &str, bool)]) -> SqlitePool {
    let pool = empty().await;
    for (id, name, admin) in users {
        sqlx::query("INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (?, ?, 'x', ?, 0)")
            .bind(id)
            .bind(name)
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool
}
