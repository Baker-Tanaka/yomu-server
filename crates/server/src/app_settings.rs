//! サーバー全体の設定（`app_settings`。キーと JSON）の読み書き。

use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::SqlitePool;

use crate::clock::now_secs;
use crate::error::{AppError, AppResult};

/// 保存してある設定（無い・壊れているなら既定）。
pub async fn load<T: DeserializeOwned + Default>(pool: &SqlitePool, key: &str) -> sqlx::Result<T> {
    let stored: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(stored
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

pub async fn save<T: Serialize>(pool: &SqlitePool, key: &str, value: &T) -> AppResult<()> {
    let json = serde_json::to_string(value).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO app_settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(json)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}
