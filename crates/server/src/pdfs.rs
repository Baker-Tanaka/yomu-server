//! アップロードした PDF の管理（`/api/pdfs`）。
//!
//! - ログインしていれば誰でもアップロードできる。見られるのはアップロードした本人だけ。
//!   本人が共有リンク（共有キー = 中身の SHA-256）を渡した相手は、リンクを開くと自分の PDF に加えて見られる
//! - 中身は SQLite の pdf_blobs に、全員で 1 つにまとめて保存する（同じファイルを何人が持っていても 1 回だけ）。
//!   pdf_docs は利用者ごとの題名などだけを持ち、sha256 で中身を指す。誰も持たなくなった中身はトリガーで消す。
//!   1 つの上限は PDF_MAX_MB、全員の合計の上限は PDF_STORE_MAX_MB
//! - サーバーが論文のサイトから取ってきた PDF（fetched）は、ほかの利用者が同じ論文を開いたときにもそのまま使う
//! - 中身が PDF（`%PDF-` で始まる）かを確かめる。同じファイルを二度上げたら、前のものを返す
//! - 配信するときは `Content-Security-Policy: sandbox` と `nosniff` を付ける（画面は Rust の hayro で描く。crates/pdf-worker）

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
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};

/// 一覧に出す最大件数
const LIST_LIMIT: i64 = 500;

type ItemRow = (
    i64,
    String,
    String,
    i64,
    i64,
    Option<i64>,
    String,
    Option<i64>,
);

fn to_item(
    (id, title, filename, size, created_at, last_opened_at, sha256, expires_at): ItemRow,
) -> PdfItem {
    PdfItem {
        id,
        title,
        filename,
        size,
        created_at,
        last_opened_at,
        share_key: sha256,
        expires_at,
    }
}

/// 中身が PDF か（先頭 1KB の中に `%PDF-` がある。PDF の仕様でもその範囲にあればよい）。
/// その前に `<` があれば、印だけ付けた HTML・SVG とみなして断る。
pub fn is_pdf(data: &[u8]) -> bool {
    let head = &data[..data.len().min(1024)];
    head.windows(5)
        .position(|w| w == b"%PDF-")
        .is_some_and(|at| !head[..at].contains(&b'<'))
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

/// 保存している PDF の中身の合計（全員で 1 つにまとめた分。同じ中身を何人が持っていても 1 回だけ数える）
async fn used_bytes(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COALESCE(SUM(size), 0) FROM pdf_blobs")
        .fetch_one(pool)
        .await
}

async fn get_item(pool: &SqlitePool, uid: i64, id: i64) -> sqlx::Result<Option<PdfItem>> {
    let row: Option<ItemRow> = sqlx::query_as(
        "SELECT id, title, filename, size, created_at, last_opened_at, sha256, expires_at FROM pdf_docs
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
        "SELECT id, title, filename, size, created_at, last_opened_at, sha256, expires_at FROM pdf_docs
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
    crate::audit::note(format!("PDF: {title}"));
    let item = store(&state, user.id, title, filename, body, false).await?;
    tracing::info!(id = item.id, size = item.size, user = %user.name, "pdf uploaded");
    Ok(Json(item))
}

/// サーバーが論文のサイトから取ってきた PDF のうち、ファイル名が `filename` のもの（論文の PDF を二度取らないために使う）。
/// 自分が持っていなくても、ほかの利用者のために取ってきたものがあれば、自分の PDF に加えて返す
/// （論文の PDF は公開されているもの。アップロードした PDF はファイル名が同じでも使わない）。
pub async fn find_fetched(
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
    if let Some(id) = id {
        return get_item(pool, uid, id).await;
    }
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT OR IGNORE INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched)
         SELECT ?1, title, filename, size, sha256, ?2, 1 FROM pdf_docs
         WHERE fetched = 1 AND filename = ?3
         ORDER BY id DESC LIMIT 1
         RETURNING id",
    )
    .bind(uid)
    .bind(now_secs())
    .bind(filename)
    .fetch_optional(pool)
    .await?;
    match id {
        Some(id) => get_item(pool, uid, id).await,
        None => Ok(None),
    }
}

/// 中身の SHA-256（16 進 64 桁）。
async fn sha256_hex(body: Bytes) -> AppResult<String> {
    tokio::task::spawn_blocking(move || {
        Sha256::digest(&body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))
}

fn store_full(store_max: i64) -> AppError {
    AppError::BadRequest(format!(
        "PDF の保存領域がいっぱいです（全体で {} MB まで）。要らない PDF を消してください",
        store_max >> 20
    ))
}

/// ほかの利用者がいるサーバーでは、1 人で全体の半分まで（1 人が全員の保存領域を使い切れないように）。
async fn check_user_quota(pool: &SqlitePool, uid: i64, size: i64, store_max: i64) -> AppResult<()> {
    let (users, mine): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM users), (SELECT COALESCE(SUM(size), 0) FROM pdf_docs WHERE user_id = ?)",
    )
    .bind(uid)
    .fetch_one(pool)
    .await?;
    if users > 1 && mine + size > store_max / 2 {
        return Err(AppError::BadRequest(format!(
            "1 人で保存できる PDF は {} MB までです。要らない PDF を消してください",
            (store_max / 2) >> 20
        )));
    }
    Ok(())
}

/// PDF（中身は確かめ済み）を利用者の PDF として保存する。`fetched` はサーバーが論文のサイトから取ってきたもの。
/// 自分が同じ中身を持っていればそれを返す。中身は全員で 1 つにまとめ、ほかの人が同じ中身を持っていれば容量を増やさない。
/// 全体の上限を超えるなら 400。
pub async fn store(
    state: &AppState,
    uid: i64,
    title: String,
    filename: String,
    body: Bytes,
    fetched: bool,
) -> AppResult<PdfItem> {
    let sha = sha256_hex(body.clone()).await?;
    store_with_sha(
        &state.db,
        uid,
        title,
        filename,
        body,
        &sha,
        fetched,
        state.config.pdf_store_max_bytes as i64,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn store_with_sha(
    pool: &SqlitePool,
    uid: i64,
    title: String,
    filename: String,
    body: Bytes,
    sha: &str,
    fetched: bool,
    store_max: i64,
) -> AppResult<PdfItem> {
    // 同じファイルがあればそれを返す
    if let Some(item) = own_by_key(pool, uid, sha).await? {
        if item.expires_at.is_none() {
            return Ok(item);
        }
        // 期限つきで受け取ったものと同じファイルを自分で用意したら、期限は無くなる
        sqlx::query("UPDATE pdf_docs SET expires_at = NULL, fetched = ? WHERE id = ?")
            .bind(fetched)
            .bind(item.id)
            .execute(pool)
            .await?;
        return Ok(PdfItem {
            expires_at: None,
            ..item
        });
    }
    let size = body.len() as i64;
    check_user_quota(pool, uid, size, store_max).await?;
    let created_at = now_secs();
    // 中身の追加（容量の確認つき）と利用者の行の追加を 1 つのトランザクションで行う。
    // 途中で誰かが同じ中身の最後の 1 件を消しても、中身が消えないようにするため
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO pdf_blobs (sha256, size, data, created_at)
         SELECT ?1, ?2, ?3, ?4
         WHERE NOT EXISTS (SELECT 1 FROM pdf_blobs WHERE sha256 = ?1)
           AND (SELECT COALESCE(SUM(size), 0) FROM pdf_blobs) + ?2 <= ?5",
    )
    .bind(sha)
    .bind(size)
    .bind(body.as_ref())
    .bind(created_at)
    .bind(store_max)
    .execute(&mut *tx)
    .await?;
    let has_blob: Option<i64> = sqlx::query_scalar("SELECT 1 FROM pdf_blobs WHERE sha256 = ?")
        .bind(sha)
        .fetch_optional(&mut *tx)
        .await?;
    if has_blob.is_none() {
        return Err(store_full(store_max));
    }
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT OR IGNORE INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(uid)
    .bind(&title)
    .bind(&filename)
    .bind(size)
    .bind(sha)
    .bind(created_at)
    .bind(fetched)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    match id {
        Some(id) => Ok(PdfItem {
            id,
            title,
            filename,
            size,
            created_at,
            last_opened_at: None,
            share_key: sha.to_string(),
            expires_at: None,
        }),
        // 同時に同じファイルを上げて、もう一方が先に加えたとき
        None => own_by_key(pool, uid, sha)
            .await?
            .ok_or_else(|| AppError::Internal(anyhow::anyhow!("pdf row vanished"))),
    }
}

/// 共有キー（中身の SHA-256）の PDF を `uid` の PDF に加える（中身は写さず、全員で 1 つのものを指す）。
/// すでに持っていればそれを返す。誰も持っていなければ NotFound。
pub async fn import_shared(pool: &SqlitePool, uid: i64, key: &str) -> AppResult<PdfItem> {
    if !is_share_key(key) {
        return Err(AppError::BadRequest("共有リンクの形が違います".into()));
    }
    let own = own_by_key(pool, uid, key).await?;
    if let Some(item) = own.as_ref().filter(|i| i.expires_at.is_none()) {
        return Ok(item.clone());
    }
    // 共有を取り消した PDF・共有していない PDF・題名だけの共有・期限の過ぎた共有は取り込めない
    let Some(grant) = crate::shares::pdf_grant(pool, key, uid).await? else {
        // 期限つきで受け取ったものは、行（付箋・メモの置き場所）はそのまま返す
        if let Some(item) = own {
            return Ok(item);
        }
        return Err(AppError::NotFound(
            "共有された PDF が見つかりません（共有した人が消したか、共有を取り消したかもしれません）"
                .into(),
        ));
    };
    crate::shares::record_viewer(pool, uid, "pdf", key).await?;
    if let Some(item) = own {
        // 共有し直されていたら、期限を新しいものにそろえる
        sqlx::query("UPDATE pdf_docs SET expires_at = ? WHERE id = ?")
            .bind(grant.expires_at)
            .bind(item.id)
            .execute(pool)
            .await?;
        return Ok(PdfItem {
            expires_at: grant.expires_at,
            ..item
        });
    }
    // 共有した人の題名・ファイル名で加える（UNIQUE (user_id, sha256) で二重にならない）
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT OR IGNORE INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched, expires_at)
         SELECT ?1, title, filename, size, sha256, ?2, CASE WHEN ?4 IS NULL THEN fetched ELSE 0 END, ?4 FROM pdf_docs
         WHERE sha256 = ?3
         ORDER BY id LIMIT 1
         RETURNING id",
    )
    .bind(uid)
    .bind(now_secs())
    .bind(key)
    .bind(grant.expires_at)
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
    Err(AppError::NotFound(
        "共有された PDF が見つかりません（共有した人が消したかもしれません）".into(),
    ))
}

/// `POST /api/pdfs/shared/{key}` — 共有リンクの PDF を自分の PDF に加えて、その 1 件を返す。
pub async fn post_import_shared(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
) -> AppResult<Json<PdfItem>> {
    let key = key.to_ascii_lowercase();
    let item = import_shared(&state.db, user.id, &key).await?;
    crate::audit::note(format!("共有された PDF: {}", item.title));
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
    let Some(item) = get_item(&state.db, user.id, id).await? else {
        return Err(AppError::NotFound("その PDF はありません".into()));
    };
    crate::audit::note(&item.title);
    if item.expires_at.is_some_and(|t| t <= now_secs()) {
        return Err(AppError::Forbidden(
            "共有の期限が過ぎたので、この PDF は開けません（付箋とメモは残っています）。続けて読むときは、公開した人に頼んでください"
                .into(),
        ));
    }
    let data: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT b.data FROM pdf_docs d JOIN pdf_blobs b ON b.sha256 = d.sha256
         WHERE d.user_id = ? AND d.id = ?",
    )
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
        // 期限つきのものは、期限のあとにブラウザーの写しから開けないよう残さない
        HeaderValue::from_static(if item.expires_at.is_some() {
            "no-store"
        } else {
            "private, max-age=86400"
        }),
    );
    Ok(resp)
}

/// `POST /api/pdfs/{id}/open` の本文。`source_url` は論文の URL から開いたときのその URL。
#[derive(Debug, Default, Deserialize)]
pub struct OpenBody {
    #[serde(default)]
    pub source_url: Option<String>,
}

/// 見た論文に残す、PDF の出どころの URL。許可したサイトの https の論文の URL だけを使う（ほかは捨てる）。
pub fn visit_source(url: Option<&str>, allowed_hosts: &[String]) -> Option<String> {
    let url = url?.trim();
    if url.is_empty() || !url.starts_with("https://") {
        return None;
    }
    crate::preprints::parse_source(url, allowed_hosts)
        .ok()
        .map(|_| url.to_string())
}

/// PDF を開いたことを見た論文に残し（HTML の論文と同じ一覧。#113）、その PDF の付箋を返す（#112）。
/// 自分の PDF でなければ NotFound。`source_url` が無ければ、前に残した出どころを保つ。
pub async fn record_open(
    pool: &SqlitePool,
    uid: i64,
    id: i64,
    source_url: Option<&str>,
) -> AppResult<Option<paper_reader_shared::Bookmark>> {
    let Some(item) = get_item(pool, uid, id).await? else {
        return Err(AppError::NotFound("その PDF はありません".into()));
    };
    let paper_id = item.paper_id();
    let now = now_secs();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO paper_visits (user_id, paper_id, title, source_url, first_opened_at, last_opened_at, open_count)
         VALUES (?1, ?2, ?3, COALESCE(?4, ?5), ?6, ?6, 1)
         ON CONFLICT(user_id, paper_id) DO UPDATE SET title = excluded.title,
           source_url = COALESCE(?4, paper_visits.source_url),
           last_opened_at = excluded.last_opened_at, open_count = paper_visits.open_count + 1",
    )
    .bind(uid)
    .bind(&paper_id)
    .bind(&item.title)
    .bind(source_url)
    .bind(item.file_url())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    crate::db::count_visit_day(&mut tx, uid, &paper_id, now).await?;
    tx.commit().await?;
    Ok(crate::db::get_bookmark(pool, uid, &paper_id).await?)
}

/// `POST /api/pdfs/{id}/open` body: `{ source_url? }` — 開いたことを残し、付箋を返す。
pub async fn post_open(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<OpenBody>, JsonRejection>,
) -> AppResult<Json<paper_reader_shared::pdf::PdfOpenResponse>> {
    let req = json_body(body)?;
    let source = visit_source(req.source_url.as_deref(), &state.config.allowed_hosts);
    if let Some(item) = get_item(&state.db, user.id, id).await? {
        crate::audit::note(item.title);
    }
    let bookmark = record_open(&state.db, user.id, id, source.as_deref()).await?;
    Ok(Json(paper_reader_shared::pdf::PdfOpenResponse { bookmark }))
}

/// `POST /api/pdfs/{id}` body: `{ title }` — 題名を変える。
pub async fn post_rename(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<PdfRename>, JsonRejection>,
) -> AppResult<Json<PdfItem>> {
    let req = json_body(body)?;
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
    // 「続きから」などに出す、見た論文の題名もそろえる
    sqlx::query("UPDATE paper_visits SET title = ? WHERE user_id = ? AND paper_id = ?")
        .bind(&title)
        .bind(user.id)
        .bind(format!("pdf-{id}"))
        .execute(&state.db)
        .await?;
    // 公開している PDF なら、共有された論文の題名もそろえる
    sqlx::query(
        "UPDATE shares SET title = ?1 WHERE owner_id = ?2 AND kind = 'pdf' AND revoked_at IS NULL
           AND ref_id = (SELECT sha256 FROM pdf_docs WHERE user_id = ?2 AND id = ?3)",
    )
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
    if let Some(item) = get_item(&state.db, user.id, id).await? {
        crate::audit::note(format!("PDF: {}", item.title));
    }
    if !remove(&state.db, user.id, id).await? {
        return Err(AppError::NotFound("その PDF はありません".into()));
    }
    Ok(Json(json!({ "deleted": id })))
}

/// 自分の PDF を消し、その PDF の公開・リンクの共有も取り消す（記録は残す。取り込んだ人の手元の PDF は消さない）。
async fn remove(pool: &SqlitePool, uid: i64, id: i64) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let sha: Option<String> =
        sqlx::query_scalar("DELETE FROM pdf_docs WHERE user_id = ? AND id = ? RETURNING sha256")
            .bind(uid)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(sha) = sha else {
        return Ok(false);
    };
    // 消した PDF は開けないので、見た論文と付箋からも外す（#113）
    let paper_id = format!("{}{id}", paper_reader_shared::pdf::PDF_PAPER_PREFIX);
    for sql in [
        "DELETE FROM paper_visits WHERE user_id = ? AND paper_id = ?",
        "DELETE FROM paper_visit_days WHERE user_id = ? AND paper_id = ?",
        "DELETE FROM paper_bookmarks WHERE user_id = ? AND paper_id = ?",
    ] {
        sqlx::query(sql)
            .bind(uid)
            .bind(&paper_id)
            .execute(&mut *tx)
            .await?;
    }
    // 取り込んだ本文・要点・訳も、中身と一緒に消す（タグ・メモ・書誌は残す）
    for sql in [
        "DELETE FROM doc_passages WHERE user_id = ? AND item_key = 'pdf:' || ?",
        "DELETE FROM doc_titles WHERE user_id = ? AND item_key = 'pdf:' || ?",
        "DELETE FROM paper_cards WHERE user_id = ? AND item_key = 'pdf:' || ?",
    ] {
        sqlx::query(sql)
            .bind(uid)
            .bind(&sha)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "UPDATE shares SET revoked_at = ?, revoked_by = ?
         WHERE owner_id = ? AND kind = 'pdf' AND ref_id = ? AND revoked_at IS NULL",
    )
    .bind(now_secs())
    .bind(uid)
    .bind(uid)
    .bind(&sha)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_magic() {
        assert!(is_pdf(b"%PDF-1.7\n..."));
        assert!(is_pdf(b"\xef\xbb\xbf%PDF-1.4"));
        // HTML・SVG の後ろに印だけ付けたもの
        assert!(!is_pdf(b"<html><script>x</script>%PDF-1.7"));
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

    use crate::test_db::empty as test_pool;

    async fn blob_count(pool: &SqlitePool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM pdf_blobs")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// 10 バイトの PDF を `uid` の PDF として保存する（上限は 25 バイト）
    async fn put(pool: &SqlitePool, uid: i64, content: &[u8], fetched: bool) -> AppResult<PdfItem> {
        let body = Bytes::copy_from_slice(content);
        let sha = sha256_hex(body.clone()).await.unwrap();
        let name = format!("{}.pdf", &sha[..8]);
        store_with_sha(pool, uid, "t".into(), name, body, &sha, fetched, 25).await
    }

    fn hosts() -> Vec<String> {
        ["arxiv.org", "chemrxiv.org", "www.biorxiv.org"]
            .iter()
            .map(|h| h.to_string())
            .collect()
    }

    #[test]
    fn visit_source_keeps_only_allowed_https_paper_urls() {
        let h = hosts();
        assert_eq!(
            visit_source(Some("https://arxiv.org/abs/2406.01152"), &h).as_deref(),
            Some("https://arxiv.org/abs/2406.01152")
        );
        assert_eq!(
            visit_source(Some("http://arxiv.org/abs/2406.01152"), &h),
            None
        );
        assert_eq!(visit_source(Some("https://evil.example/abs/1"), &h), None);
        assert_eq!(visit_source(Some("javascript:alert(1)"), &h), None);
        assert_eq!(visit_source(Some(""), &h), None);
        assert_eq!(visit_source(None, &h), None);
    }

    async fn visits(pool: &SqlitePool, uid: i64) -> Vec<paper_reader_shared::RecentPaper> {
        crate::db::list_visits(pool, uid, 50).await.unwrap()
    }

    #[tokio::test]
    async fn opening_a_pdf_records_it_in_visited_papers() {
        let pool = test_pool().await;
        let pdf = put(&pool, 1, b"%PDF-open-", false).await.unwrap();
        let src = "https://arxiv.org/abs/2406.01152";
        record_open(&pool, 1, pdf.id, Some(src)).await.unwrap();
        let v = visits(&pool, 1).await;
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id, pdf.paper_id());
        assert_eq!(v[0].title, pdf.title);
        assert_eq!(v[0].source_url, src);
        assert_eq!(v[0].open_count, 1);
        // 見た論文から開き直す（出どころは分からない）: 前の出どころを保ち、回数を数える
        record_open(&pool, 1, pdf.id, None).await.unwrap();
        let v = visits(&pool, 1).await;
        assert_eq!(v[0].source_url, src);
        assert_eq!(v[0].open_count, 2);
        // ほかの人の一覧には出ない
        assert!(visits(&pool, 2).await.is_empty());
    }

    #[tokio::test]
    async fn an_uploaded_pdf_without_a_source_points_at_its_file() {
        let pool = test_pool().await;
        let pdf = put(&pool, 1, b"%PDF-upl--", false).await.unwrap();
        record_open(&pool, 1, pdf.id, None).await.unwrap();
        assert_eq!(visits(&pool, 1).await[0].source_url, pdf.file_url());
    }

    #[tokio::test]
    async fn someone_elses_pdf_cannot_be_opened_or_recorded() {
        let pool = test_pool().await;
        let pdf = put(&pool, 1, b"%PDF-priv-", false).await.unwrap();
        let err = record_open(&pool, 2, pdf.id, None).await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        assert!(visits(&pool, 2).await.is_empty());
    }

    #[tokio::test]
    async fn opening_returns_the_pdf_bookmark() {
        let pool = test_pool().await;
        let pdf = put(&pool, 1, b"%PDF-bm---", false).await.unwrap();
        assert_eq!(record_open(&pool, 1, pdf.id, None).await.unwrap(), None);
        crate::db::put_bookmark(&pool, 1, &pdf.paper_id(), 3, 120, "Intro")
            .await
            .unwrap();
        let b = record_open(&pool, 1, pdf.id, None).await.unwrap().unwrap();
        assert_eq!((b.block, b.offset, b.snippet.as_str()), (3, 120, "Intro"));
        // ほかの人の付箋は返さない
        let other = put(&pool, 2, b"%PDF-bm---", false).await.unwrap();
        assert_eq!(record_open(&pool, 2, other.id, None).await.unwrap(), None);
    }

    #[tokio::test]
    async fn deleting_a_pdf_removes_its_visit_and_bookmark() {
        let pool = test_pool().await;
        let pdf = put(&pool, 1, b"%PDF-del--", false).await.unwrap();
        record_open(&pool, 1, pdf.id, None).await.unwrap();
        crate::db::put_bookmark(&pool, 1, &pdf.paper_id(), 1, 0, "x")
            .await
            .unwrap();
        assert!(remove(&pool, 1, pdf.id).await.unwrap());
        assert!(visits(&pool, 1).await.is_empty());
        assert_eq!(
            crate::db::get_bookmark(&pool, 1, &pdf.paper_id())
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn store_dedups_across_users() {
        let pool = test_pool().await;
        let a = put(&pool, 1, b"%PDF-aaaaa", false).await.unwrap();
        assert_eq!(used_bytes(&pool).await.unwrap(), 10);
        assert!(get_item(&pool, 1, a.id).await.unwrap().is_some());
        assert!(
            get_item(&pool, 2, a.id).await.unwrap().is_none(),
            "ほかの利用者の PDF は見えない"
        );
        // 同じ人がもう一度上げたら前のもの
        assert_eq!(put(&pool, 1, b"%PDF-aaaaa", false).await.unwrap().id, a.id);
        // ほかの人が同じ中身を上げても、中身は 1 つで容量は増えない
        let b = put(&pool, 2, b"%PDF-aaaaa", false).await.unwrap();
        assert_ne!(b.id, a.id);
        assert_eq!(used_bytes(&pool).await.unwrap(), 10);
        assert_eq!(blob_count(&pool).await, 1);
        // 違う中身は増える。上限（25）を超えるものは入れない
        put(&pool, 2, b"%PDF-bbbbb", false).await.unwrap();
        assert_eq!(used_bytes(&pool).await.unwrap(), 20);
        assert!(matches!(
            put(&pool, 1, b"%PDF-ccccc", false).await,
            Err(AppError::BadRequest(_))
        ));
        // 上限いっぱいでも、ほかの人が持っている中身なら加えられる
        assert!(put(&pool, 3, b"%PDF-bbbbb", false).await.is_ok());
        // 1 人が消しても、ほかの人が持っていれば中身は残る。誰も持たなくなったら消える
        sqlx::query("DELETE FROM pdf_docs WHERE id = ?")
            .bind(a.id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(blob_count(&pool).await, 2);
        sqlx::query("DELETE FROM pdf_docs WHERE id = ?")
            .bind(b.id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(blob_count(&pool).await, 1);
        assert_eq!(used_bytes(&pool).await.unwrap(), 10);
    }

    #[tokio::test]
    async fn fetched_pdfs_are_reused_by_other_users() {
        let pool = test_pool().await;
        let up = put(&pool, 1, b"%PDF-up---", false).await.unwrap();
        let got = put(&pool, 1, b"%PDF-got--", true).await.unwrap();
        // 取ってきた論文の PDF は、ほかの人にも同じものを返す
        let other = find_fetched(&pool, 2, &got.filename)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(other.id, got.id);
        assert_eq!(other.share_key, got.share_key);
        assert_eq!(
            find_fetched(&pool, 2, &got.filename)
                .await
                .unwrap()
                .unwrap()
                .id,
            other.id
        );
        // アップロードした PDF は、ファイル名が同じでもほかの人には使わない
        assert!(
            find_fetched(&pool, 2, &up.filename)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            find_fetched(&pool, 1, &up.filename)
                .await
                .unwrap()
                .unwrap()
                .id,
            up.id
        );
        assert_eq!(blob_count(&pool).await, 2);
    }

    #[tokio::test]
    async fn deleting_a_published_pdf_revokes_it() {
        let pool = test_pool().await;
        let mine = put(&pool, 1, b"%PDF-pub", false).await.unwrap();
        let key = mine.share_key.clone();
        crate::shares::publish(
            &pool,
            1,
            &paper_reader_shared::publish::SharePut {
                kind: paper_reader_shared::publish::PublishKind::Pdf,
                ref_id: key.clone(),
                title: String::new(),
                authors: vec![],
                note: String::new(),
                listed: true,
                groups: vec![],
                days: None,
                meta_only: false,
            },
        )
        .await
        .unwrap();
        // ほかの人が取り込んだあとで消しても、その人の手元には残る
        let theirs = import_shared(&pool, 2, &key).await.unwrap();
        assert!(remove(&pool, 1, mine.id).await.unwrap());
        assert!(!remove(&pool, 1, mine.id).await.unwrap());
        assert!(crate::shares::list(&pool, 2).await.unwrap().is_empty());
        assert!(!crate::shares::pdf_importable(&pool, &key, 1).await.unwrap());
        assert!(get_item(&pool, 2, theirs.id).await.unwrap().is_some());
        assert_eq!(blob_count(&pool).await, 1);
    }

    #[tokio::test]
    async fn import_shared_pdf() {
        let pool = test_pool().await;
        let shared = put(&pool, 1, b"%PDF-share", false).await.unwrap();
        let key = shared.share_key.clone();
        // 形の違うキー・誰も持っていないキー
        assert!(matches!(
            import_shared(&pool, 2, "abc").await,
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            import_shared(&pool, 2, &"cd".repeat(32)).await,
            Err(AppError::NotFound(_))
        ));
        // 共有（リンクのコピー）するまでは取り込めない
        assert!(matches!(
            import_shared(&pool, 2, &key).await,
            Err(AppError::NotFound(_))
        ));
        crate::shares::publish(
            &pool,
            1,
            &paper_reader_shared::publish::SharePut {
                kind: paper_reader_shared::publish::PublishKind::Pdf,
                ref_id: key.clone(),
                title: String::new(),
                authors: vec![],
                note: String::new(),
                listed: false,
                groups: vec![],
                days: None,
                meta_only: false,
            },
        )
        .await
        .unwrap();
        let item = import_shared(&pool, 2, &key).await.unwrap();
        assert_eq!(item.title, shared.title);
        assert_eq!(item.share_key, key);
        assert_ne!(item.id, shared.id);
        assert!(get_item(&pool, 2, item.id).await.unwrap().is_some());
        // 中身は写さない
        assert_eq!(blob_count(&pool).await, 1);
        // 二度開いても同じもの。共有した本人なら自分の PDF
        assert_eq!(import_shared(&pool, 2, &key).await.unwrap().id, item.id);
        assert_eq!(import_shared(&pool, 1, &key).await.unwrap().id, shared.id);
    }

    #[tokio::test]
    async fn migration_moves_existing_pdfs_into_blobs() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let migrator = sqlx::migrate!("./migrations");
        // 0017 まで流して、前の形で PDF を入れてから残りを流す
        for m in migrator.iter().filter(|m| m.version <= 17) {
            sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql(sqlx::AssertSqlSafe(
            "INSERT INTO pdf_docs (user_id, title, filename, size, sha256, data, created_at) VALUES
               (1, 'a', 'a.pdf', 3, 'h1', x'010203', 0),
               (2, 'a', 'a.pdf', 3, 'h1', x'010203', 1),
               (2, 'b', 'b.pdf', 2, 'h2', x'0405', 2)"
                .to_string(),
        ))
        .execute(&pool)
        .await
        .unwrap();
        for m in migrator.iter().filter(|m| m.version > 17) {
            sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
        }
        assert_eq!(blob_count(&pool).await, 2);
        assert_eq!(used_bytes(&pool).await.unwrap(), 5);
        let data: Vec<u8> = sqlx::query_scalar("SELECT data FROM pdf_blobs WHERE sha256 = 'h1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(data, vec![1, 2, 3]);
        assert!(get_item(&pool, 2, 3).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn one_user_cannot_use_up_the_whole_store() {
        let pool = crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await;
        // 上限は全体で 25 バイト。1 人では半分（12 バイト）まで
        put(&pool, 1, b"%PDF-aaaaa", false).await.unwrap();
        assert!(put(&pool, 1, b"%PDF-bbbbb", false).await.is_err());
        put(&pool, 2, b"%PDF-ccccc", false).await.unwrap();
        // 1 人で使っているサーバーでは、全体の上限まで使える
        let alone = crate::test_db::with_users(&[(1, "a", true)]).await;
        put(&alone, 1, b"%PDF-aaaaa", false).await.unwrap();
        put(&alone, 1, b"%PDF-bbbbb", false).await.unwrap();
    }
}
