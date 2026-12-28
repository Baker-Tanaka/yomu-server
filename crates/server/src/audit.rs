//! 操作の記録（監査）: `GET /api/audit`・`GET /api/audit/csv`・`PUT /api/audit`（Web アプリのアドミンだけ）。
//!
//! - どの要求を残すかは shared の `governance::audit_action` で決める。断った・失敗した操作も状態つきで残す
//! - 選択した文字・質問・解説の中身は残さない（残すのは誰が・いつ・何に・何をしたか）
//! - 対象は、ハンドラが [`note`] で題名などを知らせ、無ければパスとクエリから作る
//! - 利用者を消しても残す。古いものは設定の日数で消す

use std::cell::RefCell;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use paper_reader_shared::governance::{
    AUDIT_PAGE, AuditEntry, AuditQuery, AuditResponse, AuditSettings, audit_label, csv_field,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::app_settings;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};

const SETTINGS_KEY: &str = "audit";
/// 対象の長さの上限（文字数）
const MAX_TARGET_CHARS: usize = 300;
/// CSV に書き出す最大の件数（新しい順）
const CSV_LIMIT: i64 = 100_000;

tokio::task_local! {
    /// いまの要求で、記録に残す対象（ハンドラが入れる）
    static NOTE: RefCell<Option<String>>;
}

/// いまの要求の対象を、読んで分かる形（題名など）で知らせる。
pub fn note(target: impl Into<String>) {
    let target = target.into();
    // 記録の外（テストなど）で呼ばれたら何もしない
    let _ = NOTE.try_with(|n| *n.borrow_mut() = Some(target));
}

/// 要求を処理し、ハンドラが [`note`] で知らせた対象と一緒に返す。
pub async fn scope<F: Future<Output = Response>>(fut: F) -> (Response, Option<String>) {
    NOTE.scope(RefCell::new(None), async move {
        let resp = fut.await;
        let note = NOTE.with(|n| n.borrow_mut().take());
        (resp, note)
    })
    .await
}

/// パスとクエリから作る対象（`url=` などの値を読める形にする）。
pub fn default_target(method: &str, path: &str, query: Option<&str>) -> String {
    let values: Vec<String> = url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .map(|(k, v)| match k.as_ref() {
            "url" => v.into_owned(),
            _ => format!("{k}={v}"),
        })
        .collect();
    if path == "/paper" {
        return values.join(" ");
    }
    format!("{method} {path} {}", values.join(" "))
        .trim()
        .to_string()
}

fn clean_target(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TARGET_CHARS)
        .collect()
}

/// 1 件残す。書けなくても操作は止めない（ログに出す）。
pub async fn record(
    pool: &SqlitePool,
    user_id: i64,
    user_name: &str,
    action: &str,
    target: &str,
    status: u16,
) {
    let r = sqlx::query(
        "INSERT INTO audit_log (at, user_id, user_name, action, target, status) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(now_secs())
    .bind(user_id)
    .bind(user_name)
    .bind(action)
    .bind(clean_target(target))
    .bind(i64::from(status))
    .execute(pool)
    .await;
    if let Err(e) = r {
        tracing::error!(error = %e, action, "failed to write audit log");
    }
}

/// 設定の日数より古い記録を消す。
pub async fn prune(pool: &SqlitePool, now: i64) -> sqlx::Result<u64> {
    let s: AuditSettings = app_settings::load(pool, SETTINGS_KEY).await?;
    let before = now - s.normalized().keep_days * 86_400;
    Ok(sqlx::query("DELETE FROM audit_log WHERE at < ?")
        .bind(before)
        .execute(pool)
        .await?
        .rows_affected())
}

/// 6 時間ごとに古い記録を消す。
pub fn spawn_pruner(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(6 * 60 * 60));
        loop {
            tick.tick().await;
            match prune(&state.db, now_secs()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(rows = n, "old audit log removed"),
                Err(e) => tracing::warn!(error = %e, "failed to prune audit log"),
            }
        }
    });
}

type Row = (i64, i64, String, String, String, i64);

async fn list(pool: &SqlitePool, q: &AuditQuery, limit: i64) -> sqlx::Result<Vec<AuditEntry>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, at, user_name, action, target, status FROM audit_log
         WHERE (?1 = '' OR user_name = ?1 COLLATE NOCASE) AND (?2 = '' OR action = ?2)
           AND (?3 = '' OR instr(lower(target), lower(?3)) > 0) AND (?4 <= 0 OR id < ?4)
         ORDER BY id DESC LIMIT ?5",
    )
    .bind(q.user.trim())
    .bind(q.action.trim())
    .bind(q.q.trim())
    .bind(q.before)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, at, user, action, target, status)| AuditEntry {
            id,
            at,
            user,
            action,
            target,
            status,
        })
        .collect())
}

fn parse_query(q: Result<Query<AuditQuery>, QueryRejection>) -> AppResult<AuditQuery> {
    q.map(|Query(q)| q)
        .map_err(|e| AppError::BadRequest(format!("クエリが不正です: {e}")))
}

/// `GET /api/audit?user=&action=&q=&before=`
pub async fn get_audit(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> AppResult<Json<AuditResponse>> {
    user.require_admin()?;
    let q = parse_query(query)?;
    let mut items = list(&state.db, &q, AUDIT_PAGE as i64 + 1).await?;
    let more = items.len() > AUDIT_PAGE;
    items.truncate(AUDIT_PAGE);
    let settings: AuditSettings = app_settings::load(&state.db, SETTINGS_KEY).await?;
    Ok(Json(AuditResponse {
        items,
        settings: settings.normalized(),
        more,
    }))
}

/// `PUT /api/audit` — 残す日数を決める。
pub async fn put_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AuditSettings>, JsonRejection>,
) -> AppResult<Json<AuditSettings>> {
    user.require_admin()?;
    let s = json_body(body)?.normalized();
    app_settings::save(&state.db, SETTINGS_KEY, &s).await?;
    note(format!("操作の記録を残す日数: {} 日", s.keep_days));
    prune(&state.db, now_secs()).await?;
    Ok(Json(s))
}

/// 日本時間の `YYYY-MM-DD HH:MM:SS`。
fn jst(at: i64) -> String {
    let t = at + 9 * 3600;
    let day = paper_reader_shared::dashboard::day_label(t.div_euclid(86_400));
    let s = t.rem_euclid(86_400);
    format!("{day} {:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// 記録を CSV にする（Excel で開けるよう BOM と CRLF を付ける）。
fn to_csv(items: &[AuditEntry]) -> String {
    let mut out = String::from("\u{feff}日時（日本時間）,利用者,操作,対象,結果\r\n");
    for i in items {
        let result = if i.status < 400 { "成功" } else { "失敗" };
        let cells = [
            jst(i.at),
            i.user.clone(),
            audit_label(&i.action).to_string(),
            i.target.clone(),
            format!("{result}（{}）", i.status),
        ];
        let line: Vec<String> = cells.iter().map(|c| csv_field(c)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

/// `GET /api/audit/csv` — 同じしぼり込みで CSV にする。
pub async fn get_csv(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> AppResult<Response> {
    user.require_admin()?;
    let q = parse_query(query)?;
    let items = list(&state.db, &q, CSV_LIMIT).await?;
    note(format!("操作の記録 {} 件", items.len()));
    Ok(download(
        to_csv(&items),
        "text/csv; charset=utf-8",
        "yomu-audit.csv",
    ))
}

/// ファイルとして保存させる応答。`file_name` は ASCII の固定の名前。
pub fn download(body: String, content_type: &'static str, file_name: &'static str) -> Response {
    let mut resp = body.into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{file_name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_filters_and_prunes() {
        let pool = crate::test_db::empty().await;
        record(
            &pool,
            1,
            "alice",
            "open",
            "https://arxiv.org/abs/1706.03762",
            200,
        )
        .await;
        record(&pool, 2, "bob", "share", "秘密の\n報告", 403).await;
        let all = list(&pool, &AuditQuery::default(), 10).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].target, "秘密の 報告");
        let q = AuditQuery {
            user: "Alice".into(),
            ..Default::default()
        };
        assert_eq!(list(&pool, &q, 10).await.unwrap().len(), 1);
        let q = AuditQuery {
            q: "1706".into(),
            before: all[0].id,
            ..Default::default()
        };
        assert_eq!(list(&pool, &q, 10).await.unwrap().len(), 1);
        // 既定の日数より古くなったら消える
        assert_eq!(prune(&pool, now_secs()).await.unwrap(), 0);
        assert_eq!(prune(&pool, now_secs() + 366 * 86_400).await.unwrap(), 2);
    }

    #[test]
    fn target_and_csv_are_readable() {
        assert_eq!(
            default_target(
                "GET",
                "/paper",
                Some("url=https%3A%2F%2Farxiv.org%2Fabs%2F1")
            ),
            "https://arxiv.org/abs/1"
        );
        assert_eq!(
            default_target("DELETE", "/shares", Some("id=3")),
            "DELETE /shares id=3"
        );
        let csv = to_csv(&[AuditEntry {
            id: 1,
            at: 0,
            user: "a".into(),
            action: "open".into(),
            target: "=1+1".into(),
            status: 200,
        }]);
        assert!(csv.contains("\"1970-01-01 09:00:00\",\"a\",\"開く\",\"'=1+1\",\"成功（200）\""));
    }

    #[tokio::test]
    async fn handler_note_reaches_the_record() {
        let (_, n) = scope(async {
            note("題名");
            ().into_response()
        })
        .await;
        assert_eq!(n.as_deref(), Some("題名"));
    }
}
