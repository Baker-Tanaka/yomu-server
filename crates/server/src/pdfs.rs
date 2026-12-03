//! アップロードした PDF の管理（`/api/pdfs`）。
//!
//! - ログインしていれば誰でもアップロードできる。見られるのはアップロードした本人だけ。
//!   本人が共有リンク（共有キー = 中身の SHA-256）を渡した相手は、リンクを開くと自分の PDF に加えて見られる
//! - 中身は SQLite（pdf_docs）に保存する。1 つの上限は PDF_MAX_MB、全員の合計の上限は PDF_STORE_MAX_MB
//! - 中身が PDF（`%PDF-` で始まる）かを確かめる。同じファイルを二度上げたら、前のものを返す
//! - 配信するときは `Content-Security-Policy: sandbox` と `nosniff` を付ける（画面は PDF.js で描く）

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use paper_reader_shared::pdf::{
    MAX_PDF_TITLE_CHARS, PdfItem, PdfListResponse, PdfRename, is_share_key,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};

/// 一覧に出す最大件数
const LIST_LIMIT: i64 = 500;

type ItemRow = (i64, String, String, i64, i64, Option<i64>, String);

fn to_item((id, title, filename, size, created_at, last_opened_at, sha256): ItemRow) -> PdfItem {
    PdfItem {
        id,
        title,
        filename,
        size,
        created_at,
        last_opened_at,
        share_key: sha256,
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 中身が PDF か（先頭 1KB の中に `%PDF-` がある。PDF の仕様でもその範囲にあればよい）。
pub fn is_pdf(data: &[u8]) -> bool {
    let head = &data[..data.len().min(1024)];
    head.windows(5).any(|w| w == b"%PDF-")
}

/// 題名を整える（制御文字を除き、空白をまとめ、長さを切る）。
pub fn clean_title(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let s = paper_reader_shared::normalize_whitespace(&s);
    s.chars().take(MAX_PDF_TITLE_CHARS).collect()
}

/// ファイル名から題名を作る（パスと拡張子 .pdf を除く）。空なら「無題の PDF」。
pub fn title_from_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let base = match base.len().checked_sub(4) {
        Some(i) if base.is_char_boundary(i) && base[i..].eq_ignore_ascii_case(".pdf") => &base[..i],
        _ => base,
    };
    let t = clean_title(base);
    if t.is_empty() {
        "無題の PDF".into()
    } else {
        t
    }
}

async fn used_bytes(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COALESCE(SUM(size), 0) FROM pdf_docs")
        .fetch_one(pool)
        .await
}

async fn get_item(pool: &SqlitePool, uid: i64, id: i64) -> sqlx::Result<Option<PdfItem>> {
    let row: Option<ItemRow> = sqlx::query_as(
        "SELECT id, title, filename, size, created_at, last_opened_at, sha256 FROM pdf_docs
         WHERE user_id = ? AND id = ?",
    )
    .bind(uid)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(to_item))
}

/// `GET /api/pdfs` — 自分の PDF（新しい順）と使用量。
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<PdfListResponse>> {
    let rows: Vec<ItemRow> = sqlx::query_as(
        "SELECT id, title, filename, size, created_at, last_opened_at, sha256 FROM pdf_docs
         WHERE user_id = ? ORDER BY COALESCE(last_opened_at, created_at) DESC, id DESC LIMIT ?",
    )
    .bind(user.id)
    .bind(LIST_LIMIT)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(PdfListResponse {
        items: rows.into_iter().map(to_item).collect(),
        used_bytes: used_bytes(&state.db).await?,
        store_max_bytes: state.config.pdf_store_max_bytes as i64,
        file_max_bytes: state.config.pdf_max_bytes as i64,
    }))
}

#[derive(Deserialize)]
pub struct UploadQuery {
    #[serde(default)]
    name: String,
}

/// `POST /api/pdfs?name=<ファイル名>` — 本文に PDF の中身をそのまま送る。
pub async fn post_upload(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> AppResult<Json<PdfItem>> {
    let max = state.config.pdf_max_bytes;
    if body.is_empty() {
        return Err(AppError::BadRequest("ファイルが空です".into()));
    }
    if body.len() as u64 > max {
        return Err(AppError::BadRequest(format!(
            "PDF は 1 つ {} MB までです",
            max >> 20
        )));
    }
    if !is_pdf(&body) {
        return Err(AppError::BadRequest("PDF ファイルではありません".into()));
    }
    let filename = clean_title(q.name.rsplit(['/', '\\']).next().unwrap_or(""));
    let title = title_from_filename(&q.name);
    let item = store(&state, user.id, title, filename, body).await?;
    tracing::info!(id = item.id, size = item.size, user = %user.name, "pdf uploaded");
    Ok(Json(item))
}

/// 自分の PDF のうち、ファイル名が `filename` のもの（サーバーが取ってきた論文の PDF を二度取らないために使う）。
pub async fn find_by_filename(
    pool: &SqlitePool,
    uid: i64,
    filename: &str,
) -> sqlx::Result<Option<PdfItem>> {
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM pdf_docs WHERE user_id = ? AND filename = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(uid)
    .bind(filename)
    .fetch_optional(pool)
    .await?;
    match id {
        Some(id) => get_item(pool, uid, id).await,
        None => Ok(None),
    }
}

/// PDF（中身は確かめ済み）を利用者の PDF として保存する。同じ中身があればそれを返す。全体の上限を超えるなら 400。
pub async fn store(
    state: &AppState,
    uid: i64,
    title: String,
    filename: String,
    body: Bytes,
) -> AppResult<PdfItem> {
    let data = body.clone();
    let sha = tokio::task::spawn_blocking(move || {
        Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))?;

    // 同じファイルがあればそれを返す
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT id FROM pdf_docs WHERE user_id = ? AND sha256 = ?")
            .bind(uid)
            .bind(&sha)
            .fetch_optional(&state.db)
            .await?;
    if let Some(id) = existing
        && let Some(item) = get_item(&state.db, uid, id).await?
    {
        return Ok(item);
    }

    let size = body.len() as i64;
    let store_max = state.config.pdf_store_max_bytes as i64;
    let created_at = now_secs();
    // 容量の確認と追加を 1 つの文で行い、同時のアップロードでも上限を超えないようにする
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO pdf_docs (user_id, title, filename, size, sha256, data, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
         WHERE (SELECT COALESCE(SUM(size), 0) FROM pdf_docs) + ?4 <= ?8
         RETURNING id",
    )
    .bind(uid)
    .bind(&title)
    .bind(&filename)
    .bind(size)
    .bind(&sha)
    .bind(body.as_ref())
    .bind(created_at)
    .bind(store_max)
    .fetch_optional(&state.db)
    .await?;
    let Some(id) = id else {
        return Err(AppError::BadRequest(format!(
            "PDF の保存領域がいっぱいです（全体で {} MB まで）。要らない PDF を消してください",
            store_max >> 20
        )));
    };
    Ok(PdfItem {
        id,
        title,
        filename,
        size,
        created_at,
        last_opened_at: None,
        share_key: sha,
    })
}

/// 共有キー（中身の SHA-256）の PDF を `uid` の PDF に加える。すでに持っていればそれを返す。
/// 誰も持っていなければ NotFound、全体の上限を超えるなら BadRequest。
pub async fn import_shared(
    pool: &SqlitePool,
    uid: i64,
    key: &str,
    store_max: i64,
) -> AppResult<PdfItem> {
    if !is_share_key(key) {
        return Err(AppError::BadRequest("共有リンクの形が違います".into()));
    }
    if let Some(item) = own_by_key(pool, uid, key).await? {
        return Ok(item);
    }
    // 共有した人の題名・ファイル名で写す。容量の確認と追加は 1 つの文で行う（UNIQUE (user_id, sha256) で二重にならない）
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT OR IGNORE INTO pdf_docs (user_id, title, filename, size, sha256, data, created_at)
         SELECT ?1, title, filename, size, sha256, data, ?2 FROM pdf_docs
         WHERE sha256 = ?3
           AND (SELECT COALESCE(SUM(size), 0) FROM pdf_docs) + size <= ?4
         ORDER BY id LIMIT 1
         RETURNING id",
    )
    .bind(uid)
    .bind(now_secs())
    .bind(key)
    .bind(store_max)
    .fetch_optional(pool)
    .await?;
    if let Some(id) = id
        && let Some(item) = get_item(pool, uid, id).await?
    {
        return Ok(item);
    }
    // 同時に開いて、もう一方が先に加えたとき
    if let Some(item) = own_by_key(pool, uid, key).await? {
        return Ok(item);
    }
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM pdf_docs WHERE sha256 = ? LIMIT 1")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(
            "共有された PDF が見つかりません（共有した人が消したかもしれません）".into(),
        ));
    }
    Err(AppError::BadRequest(format!(
        "PDF の保存領域がいっぱいです（全体で {} MB まで）。要らない PDF を消してください",
        store_max >> 20
    )))
}

/// `POST /api/pdfs/shared/{key}` — 共有リンクの PDF を自分の PDF に加えて、その 1 件を返す。
pub async fn post_import_shared(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
) -> AppResult<Json<PdfItem>> {
    let key = key.to_ascii_lowercase();
    let store_max = state.config.pdf_store_max_bytes as i64;
    let item = import_shared(&state.db, user.id, &key, store_max).await?;
    tracing::info!(id = item.id, user = %user.name, "shared pdf opened");
    Ok(Json(item))
}

/// 自分の PDF のうち、共有キー（中身の SHA-256）が `key` のもの。
async fn own_by_key(pool: &SqlitePool, uid: i64, key: &str) -> sqlx::Result<Option<PdfItem>> {
    let id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM pdf_docs WHERE user_id = ? AND sha256 = ?")
            .bind(uid)
            .bind(key)
            .fetch_optional(pool)
            .await?;
    match id {
        Some(id) => get_item(pool, uid, id).await,
        None => Ok(None),
    }
}

/// `GET /api/pdfs/{id}/file` — 中身。開いた時刻を記録する。
pub async fn get_file(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let data: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT data FROM pdf_docs WHERE user_id = ? AND id = ?")
            .bind(user.id)
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some(data) = data else {
        return Err(AppError::NotFound("その PDF はありません".into()));
    };
    if let Err(e) = sqlx::query("UPDATE pdf_docs SET last_opened_at = ? WHERE id = ?")
        .bind(now_secs())
        .bind(id)
        .execute(&state.db)
        .await
    {
        tracing::warn!(error = %e, "failed to record pdf open");
    }
    let mut resp = data.into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    // 本人だけが見るもの。同じ ID の中身は変わらない
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(resp)
}

/// `POST /api/pdfs/{id}` body: `{ title }` — 題名を変える。
pub async fn post_rename(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<PdfRename>, JsonRejection>,
) -> AppResult<Json<PdfItem>> {
    let Json(req) =
        body.map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))?;
    let title = clean_title(&req.title);
    if title.is_empty() {
        return Err(AppError::BadRequest("題名を入れてください".into()));
    }
    sqlx::query("UPDATE pdf_docs SET title = ? WHERE user_id = ? AND id = ?")
        .bind(&title)
        .bind(user.id)
        .bind(id)
        .execute(&state.db)
        .await?;
    get_item(&state.db, user.id, id)
        .await?
        .map(Json)
        .ok_or_else(|| AppError::NotFound("その PDF はありません".into()))
}

/// `DELETE /api/pdfs/{id}`
pub async fn delete_pdf(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query("DELETE FROM pdf_docs WHERE user_id = ? AND id = ?")
        .bind(user.id)
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound("その PDF はありません".into()));
    }
    Ok(Json(json!({ "deleted": id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_magic() {
        assert!(is_pdf(b"%PDF-1.7\n..."));
        assert!(is_pdf(b"\xef\xbb\xbf%PDF-1.4"));
        assert!(!is_pdf(b"<html>"));
        assert!(!is_pdf(b""));
        let mut late = vec![b' '; 2000];
        late.extend_from_slice(b"%PDF-1.7");
        assert!(!is_pdf(&late));
    }

    #[test]
    fn titles() {
        assert_eq!(
            title_from_filename("Attention Is All You Need.pdf"),
            "Attention Is All You Need"
        );
        assert_eq!(title_from_filename("C:\\docs\\paper.PDF"), "paper");
        assert_eq!(title_from_filename("a/b/report"), "report");
        assert_eq!(title_from_filename(".pdf"), "無題の PDF");
        assert_eq!(title_from_filename(""), "無題の PDF");
        assert_eq!(title_from_filename("日本語.pdf"), "日本語");
        assert_eq!(clean_title("a\u{0}\nb  c"), "a b c");
        assert_eq!(
            clean_title(&"x".repeat(300)).chars().count(),
            MAX_PDF_TITLE_CHARS
        );
    }

    #[tokio::test]
    async fn store_limit_and_owner() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO pdf_docs (user_id, title, filename, size, sha256, data, created_at)
             VALUES (1, 't', 't.pdf', 10, 'h', x'00', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(used_bytes(&pool).await.unwrap(), 10);
        assert!(get_item(&pool, 1, 1).await.unwrap().is_some());
        assert!(
            get_item(&pool, 2, 1).await.unwrap().is_none(),
            "ほかの利用者の PDF は見えない"
        );
    }

    #[tokio::test]
    async fn import_shared_pdf() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let key = "ab".repeat(32);
        sqlx::query(
            "INSERT INTO pdf_docs (user_id, title, filename, size, sha256, data, created_at)
             VALUES (1, 'Shared', 's.pdf', 10, ?, x'00', 0)",
        )
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
        // 形の違うキー・誰も持っていないキー
        assert!(matches!(
            import_shared(&pool, 2, "abc", 100).await,
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            import_shared(&pool, 2, &"cd".repeat(32), 100).await,
            Err(AppError::NotFound(_))
        ));
        // 全体の上限を超えるなら加えない
        assert!(matches!(
            import_shared(&pool, 2, &key, 15).await,
            Err(AppError::BadRequest(_))
        ));
        let item = import_shared(&pool, 2, &key, 100).await.unwrap();
        assert_eq!(item.title, "Shared");
        assert_eq!(item.share_key, key);
        assert_ne!(item.id, 1);
        assert!(get_item(&pool, 2, item.id).await.unwrap().is_some());
        // 二度開いても同じもの。共有した本人なら自分の PDF
        assert_eq!(
            import_shared(&pool, 2, &key, 100).await.unwrap().id,
            item.id
        );
        assert_eq!(import_shared(&pool, 1, &key, 100).await.unwrap().id, 1);
    }
}
