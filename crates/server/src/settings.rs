//! 利用者ごとの設定: `GET /api/settings` と `PUT /api/settings`。
//!
//! いまは機能（英語・数式・学術）のオン・オフと優先順だけ。どの端末から開いても同じ設定になるよう、
//! ログイン中の利用者の user_id で保存する。保存されていなければ既定（すべてオン、いままでと同じ動き）を返す。

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use paper_reader_shared::UserSettings;
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};

pub async fn get_settings(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<UserSettings>> {
    Ok(Json(load(&state.db, user.id).await?))
}

pub async fn put_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<UserSettings>, JsonRejection>,
) -> AppResult<Json<UserSettings>> {
    let Json(req) = body.map_err(|e| AppError::BadRequest(format!("設定を解釈できません: {e}")))?;
    let settings = normalize(req);
    let json = serde_json::to_string(&settings).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO user_settings (user_id, settings, updated_at) VALUES (?, ?, ?)
         ON CONFLICT (user_id) DO UPDATE SET settings = excluded.settings, updated_at = excluded.updated_at",
    )
    .bind(user.id)
    .bind(json)
    .bind(now_secs())
    .execute(&state.db)
    .await?;
    Ok(Json(settings))
}

async fn load(pool: &SqlitePool, user_id: i64) -> sqlx::Result<UserSettings> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT settings FROM user_settings WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(parse_stored(stored.as_deref()))
}

/// 論文検索で LLM を使ってよいか（#88。利用者が ⚙ でオフにしていれば false）。
pub(crate) async fn search_llm_enabled(pool: &SqlitePool, user_id: i64) -> sqlx::Result<bool> {
    Ok(load(pool, user_id).await?.features.search_llm)
}

/// 保存した JSON を読む。無い・読めないときは既定にする（古い形でも画面が使えなくならないように）。
fn parse_stored(stored: Option<&str>) -> UserSettings {
    let parsed = stored
        .and_then(|s| serde_json::from_str::<UserSettings>(s).ok())
        .unwrap_or_default();
    normalize(parsed)
}

fn normalize(mut s: UserSettings) -> UserSettings {
    s.features = s.features.normalized();
    s
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::{Feature, FeatureSettings};

    #[test]
    fn stored_settings_fall_back_to_default() {
        assert_eq!(parse_stored(None), UserSettings::default());
        assert_eq!(parse_stored(Some("not json")), UserSettings::default());
        let s = parse_stored(Some(
            r#"{"features":{"english":false,"priority":["academic","academic"]}}"#,
        ));
        assert_eq!(
            s.features,
            FeatureSettings {
                english: false,
                priority: vec![Feature::Academic, Feature::English, Feature::Formula],
                ..Default::default()
            }
        );
    }

    #[tokio::test]
    async fn search_llm_follows_each_users_setting() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_settings (user_id, settings, updated_at) VALUES (1, ?, 0)")
            .bind(r#"{"features":{"search_llm":false}}"#)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!search_llm_enabled(&pool, 1).await.unwrap());
        // 保存していない利用者は既定（オン）
        assert!(search_llm_enabled(&pool, 2).await.unwrap());
    }
}
