//! 生成 AI 連携（#97）: `POST /api/import`（JSON か ZIP）と連携トークン（`/api/import-tokens`）。
//!
//! - 論文（arXiv などの ID）はマイライブラリに、ZIP の PDF は自分の PDF に入れ、タグ（今のタグに足す）とメモ（まだ無いときだけ）を付ける
//! - 入れたものには経緯（AI と調べもの）を `paper_origins` に残す。タグとは別なので、タグの編集では消えない
//! - 連携トークンはログインの代わりに `Authorization: Bearer` で使える（`/api/import` だけ。auth.rs）。DB にはハッシュだけを置き、
//!   中身は作ったときに 1 度だけ返す
//! - ZIP は大きさ・数・展開後の大きさに上限を付け、`manifest.json` と、フォルダを含まない `.pdf` だけを読む

use std::collections::HashMap;
use std::io::Read;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use paper_reader_shared::ai_import::{
    CheckedManifest, IMPORT_TOKEN_PREFIX, ImportItemResult, ImportManifest, ImportResult,
    ImportTarget, ImportTokenCreated, ImportTokenInfo, ImportTokenPut, LINEAGE_FILE_NAME,
    LineageImport, MANIFEST_NAME, MAX_IMPORT_TOKENS, PaperOrigin, valid_pdf_name,
};
use paper_reader_shared::mylib::{MAX_MY_LIBRARY, MAX_TAGGED_ITEMS, MAX_TAGS_PER_ITEM};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};

/// ZIP の中のファイルの数の上限（manifest.json と PDF）
pub const MAX_ZIP_ENTRIES: usize = 120;
/// 展開した合計の上限（バイト）
pub const MAX_ZIP_TOTAL: u64 = 300 << 20;
/// manifest.json の上限（バイト）
pub const MAX_MANIFEST_BYTES: u64 = 2 << 20;
/// 連携トークンの名前の上限（文字数）
const MAX_TOKEN_LABEL_CHARS: usize = 40;

/// `POST /api/import` の本文の上限（ZIP。PDF を何本か入れられるように）
pub const MAX_IMPORT_BODY: usize = 200 << 20;

// ───────────── ハンドラ ─────────────

/// `POST /api/import` — JSON（`ImportManifest`）か ZIP（`manifest.json` と PDF）を取り込む。
/// ログインのほかに、連携トークン（`Authorization: Bearer`）でも使える。
pub async fn post_import(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<ImportResult>> {
    let is_zip = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("zip"))
        || body.starts_with(b"PK\x03\x04");
    let (manifest, pdfs) = if is_zip {
        let max_entry = state.config.pdf_max_bytes;
        tokio::task::spawn_blocking(move || read_zip(&body, max_entry, MAX_ZIP_TOTAL))
            .await
            .map_err(|e| AppError::Internal(e.into()))?
            .map_err(AppError::BadRequest)?
    } else {
        let manifest = serde_json::from_slice::<ImportManifest>(&body)
            .map_err(|e| AppError::BadRequest(format!("JSON を読めません: {e}")))?;
        (manifest, HashMap::new())
    };
    let checked =
        paper_reader_shared::ai_import::check_manifest(&manifest).map_err(AppError::BadRequest)?;
    let store_max = state.config.pdf_store_max_bytes as i64;
    Ok(Json(
        import(&state.db, user.id, store_max, checked, pdfs).await?,
    ))
}

/// `GET /api/import-tokens`
pub async fn get_tokens(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Vec<ImportTokenInfo>>> {
    Ok(Json(list_tokens(&state.db, user.id).await?))
}

/// `POST /api/import-tokens` — 連携トークンを作る（中身はこの応答でだけ返す）。
pub async fn post_token(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<ImportTokenPut>, JsonRejection>,
) -> AppResult<Json<ImportTokenCreated>> {
    let Json(req) =
        body.map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))?;
    Ok(Json(create_token(&state.db, user.id, &req.label).await?))
}

#[derive(Debug, Deserialize)]
pub struct TokenQuery {
    pub id: i64,
}

/// `DELETE /api/import-tokens?id=`
pub async fn delete_token_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<TokenQuery>, QueryRejection>,
) -> AppResult<Json<Vec<ImportTokenInfo>>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("id を指定してください".into()))?;
    delete_token(&state.db, user.id, q.id).await?;
    Ok(Json(list_tokens(&state.db, user.id).await?))
}

// ───────────── 連携トークン ─────────────

/// 連携トークンを作る（上限は [`paper_reader_shared::ai_import::MAX_IMPORT_TOKENS`]）。中身はこの戻り値でだけ返す。
pub async fn create_token(
    pool: &SqlitePool,
    user_id: i64,
    label: &str,
) -> AppResult<ImportTokenCreated> {
    if label.chars().any(char::is_control) {
        return Err(AppError::BadRequest("名前に使えない文字があります".into()));
    }
    let mut label = paper_reader_shared::normalize_whitespace(label);
    if label.is_empty() {
        label = "連携".into();
    }
    if label.chars().count() > MAX_TOKEN_LABEL_CHARS {
        return Err(AppError::BadRequest(format!(
            "名前は {MAX_TOKEN_LABEL_CHARS} 文字までです"
        )));
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM import_tokens WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(pool)
        .await?;
    if n as usize >= MAX_IMPORT_TOKENS {
        return Err(AppError::BadRequest(format!(
            "連携トークンは {MAX_IMPORT_TOKENS} 個までです。使わないものを消してください"
        )));
    }
    let bytes = crate::auth::random_bytes::<32>().map_err(AppError::Internal)?;
    let token = format!(
        "{IMPORT_TOKEN_PREFIX}{}",
        paper_reader_shared::issue_qr::base64url_encode(&bytes)
    );
    let created_at = now_secs();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO import_tokens (user_id, token_hash, label, created_at) VALUES (?, ?, ?, ?)
         RETURNING id",
    )
    .bind(user_id)
    .bind(crate::auth::token_hash(&token))
    .bind(&label)
    .bind(created_at)
    .fetch_one(pool)
    .await?;
    Ok(ImportTokenCreated {
        info: ImportTokenInfo {
            id,
            label,
            created_at,
            last_used_at: None,
        },
        token,
    })
}

pub async fn list_tokens(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<ImportTokenInfo>> {
    let rows: Vec<(i64, String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, label, created_at, last_used_at FROM import_tokens WHERE user_id = ? ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, label, created_at, last_used_at)| ImportTokenInfo {
            id,
            label,
            created_at,
            last_used_at,
        })
        .collect())
}

/// 自分の連携トークンを消す（ほかの人のものは消せない）。
pub async fn delete_token(pool: &SqlitePool, user_id: i64, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM import_tokens WHERE user_id = ? AND id = ?")
        .bind(user_id)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 連携トークンの持ち主（使った時刻を記録する）。知らないトークンなら None。
pub async fn user_by_token(pool: &SqlitePool, token: &str) -> sqlx::Result<Option<CurrentUser>> {
    let hash = crate::auth::token_hash(token);
    let row: Option<(i64, String, bool)> = sqlx::query_as(
        "SELECT u.id, u.name, u.is_admin FROM import_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    if row.is_some() {
        sqlx::query("UPDATE import_tokens SET last_used_at = ? WHERE token_hash = ?")
            .bind(now_secs())
            .bind(&hash)
            .execute(pool)
            .await?;
    }
    Ok(row.map(|(id, name, admin)| CurrentUser { id, name, admin }))
}

/// `Authorization: Bearer <連携トークン>` のトークン（連携トークンの形のものだけ）。
pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    let body = token.strip_prefix(IMPORT_TOKEN_PREFIX)?;
    let ok = !body.is_empty()
        && body.len() <= 100
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| token.to_string())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ───────────── 取り込み ─────────────

/// ZIP から manifest.json と PDF（ファイル名 → 中身）を読む。上限を超える・形が違うときは理由を返す。
pub fn read_zip(
    bytes: &[u8],
    max_entry: u64,
    max_total: u64,
) -> Result<(ImportManifest, HashMap<String, Vec<u8>>), String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|_| "ZIP を読めません（壊れているか、ZIP ではありません）".to_string())?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(format!("ZIP の中のファイルは {MAX_ZIP_ENTRIES} 個までです"));
    }
    let mut manifest = None;
    let mut lineage: Option<String> = None;
    let mut pdfs = HashMap::new();
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut file = zip
            .by_index(i)
            .map_err(|_| "ZIP の中のファイルを読めません".to_string())?;
        if file.is_dir() {
            continue;
        }
        // 名前を読めないファイルは読まない
        let Ok(name) = file.name().map(|n| n.to_string()) else {
            continue;
        };
        let is_manifest = name == MANIFEST_NAME;
        let is_lineage = name == LINEAGE_FILE_NAME;
        // フォルダの中のファイル・PDF でないものは読まない（パスをそのまま使うこともしない）
        if !is_manifest && !is_lineage && !valid_pdf_name(&name) {
            continue;
        }
        let limit = if is_manifest {
            MAX_MANIFEST_BYTES.min(max_entry)
        } else if is_lineage {
            (paper_reader_shared::lineage::MAX_LINEAGE_XML_BYTES as u64).min(max_entry)
        } else {
            max_entry
        };
        // 書いてある大きさは信じず、読んだ量で数える（上限 + 1 まで読んで超えたら断る）
        let mut data = Vec::new();
        (&mut file)
            .take(limit + 1)
            .read_to_end(&mut data)
            .map_err(|_| format!("{name} を展開できません"))?;
        if data.len() as u64 > limit {
            return Err(format!("{name} が大きすぎます"));
        }
        total += data.len() as u64;
        if total > max_total {
            return Err("ZIP を展開した合計が大きすぎます".into());
        }
        if is_lineage {
            lineage = Some(
                String::from_utf8(data)
                    .map_err(|_| format!("{LINEAGE_FILE_NAME} は UTF-8 で書いてください"))?,
            );
        } else if is_manifest {
            manifest = Some(
                serde_json::from_slice::<ImportManifest>(&data)
                    .map_err(|e| format!("{MANIFEST_NAME} を読めません: {e}"))?,
            );
        } else {
            pdfs.insert(name, data);
        }
    }
    let mut manifest = manifest.ok_or_else(|| format!("ZIP に {MANIFEST_NAME} がありません"))?;
    // manifest に系統図が無ければ、ZIP の lineage.xml を使う
    if manifest.lineage.trim().is_empty()
        && let Some(xml) = lineage
    {
        manifest.lineage = xml;
    }
    Ok((manifest, pdfs))
}

/// 確かめた取り込みを `user_id` のマイライブラリ・PDF に入れる。論文ごとの結果を返す。
pub async fn import(
    pool: &SqlitePool,
    user_id: i64,
    store_max: i64,
    checked: CheckedManifest,
    mut pdfs: HashMap<String, Vec<u8>>,
) -> AppResult<ImportResult> {
    let mut result = ImportResult::default();
    for paper in checked.papers {
        let item = match paper {
            Err((title, message)) => ImportItemResult {
                title,
                ok: false,
                message,
            },
            Ok(p) => {
                let title = p.title.clone();
                match import_one(
                    pool,
                    user_id,
                    store_max,
                    &checked.ai,
                    &checked.purpose,
                    p,
                    &mut pdfs,
                )
                .await?
                {
                    Ok(key) => {
                        result.imported += 1;
                        ImportItemResult {
                            title,
                            ok: true,
                            message: key,
                        }
                    }
                    Err(message) => ImportItemResult {
                        title,
                        ok: false,
                        message,
                    },
                }
            }
        };
        result.items.push(item);
    }
    if let Some(xml) = checked.lineage {
        result.lineage = Some(
            match crate::lineage::create_chart(pool, user_id, &xml).await {
                Ok(made) => LineageImport {
                    ok: true,
                    id: Some(made.id),
                    title: made.title,
                    message: String::new(),
                },
                // XML の誤り・数の上限は、論文の取り込みは止めずに理由を返す
                Err(AppError::BadRequest(message)) => LineageImport {
                    ok: false,
                    id: None,
                    title: String::new(),
                    message,
                },
                Err(e) => return Err(e),
            },
        );
    }
    Ok(result)
}

/// 1 件を入れる。入れた先のキーか、入れられなかった理由（DB の失敗は外の Err）。
async fn import_one(
    pool: &SqlitePool,
    user_id: i64,
    store_max: i64,
    ai: &str,
    purpose: &str,
    p: paper_reader_shared::ai_import::CheckedPaper,
    pdfs: &mut HashMap<String, Vec<u8>>,
) -> AppResult<Result<String, String>> {
    let key = match &p.target {
        ImportTarget::Paper(id) => {
            let added = crate::my_library::put_item(
                pool,
                user_id,
                id,
                &p.title,
                &p.authors,
                MAX_MY_LIBRARY,
            )
            .await?;
            if !added {
                return Ok(Err(format!(
                    "マイライブラリがいっぱいです（上限 {MAX_MY_LIBRARY} 件）"
                )));
            }
            id.clone()
        }
        ImportTarget::Pdf(name) => {
            let Some(data) = pdfs.remove(name) else {
                return Ok(Err(format!("ZIP に {name} がありません")));
            };
            if !crate::pdfs::is_pdf(&data) {
                return Ok(Err(format!("{name} は PDF ではありません")));
            }
            let sha = {
                use sha2::{Digest, Sha256};
                crate::auth::hex(&Sha256::digest(&data))
            };
            match crate::pdfs::store_with_sha(
                pool,
                user_id,
                p.title.clone(),
                name.clone(),
                Bytes::from(data),
                &sha,
                false,
                store_max,
            )
            .await
            {
                Ok(item) => paper_reader_shared::mylib::pdf_tag_key(&item.share_key),
                Err(AppError::BadRequest(m)) => return Ok(Err(m)),
                Err(e) => return Err(e),
            }
        }
    };
    merge_tags(pool, user_id, &key, &p.tags).await?;
    if !p.note.is_empty() {
        let has_note: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM paper_notes WHERE user_id = ? AND item_key = ?")
                .bind(user_id)
                .bind(&key)
                .fetch_optional(pool)
                .await?;
        if has_note.is_none() {
            crate::notes::upsert(pool, user_id, &key, &p.note, false, now_secs()).await?;
        }
    }
    sqlx::query(
        "INSERT OR IGNORE INTO paper_origins (user_id, item_key, ai, purpose, imported_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(&key)
    .bind(ai)
    .bind(purpose)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(Ok(key))
}

/// 今のタグに、取り込んだタグを足す（前からのものを先に、合わせて上限まで）。
async fn merge_tags(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    tags: &[String],
) -> sqlx::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let mut merged: Vec<String> = sqlx::query_scalar(
        "SELECT tag FROM paper_tags WHERE user_id = ? AND item_key = ? ORDER BY created_at, tag",
    )
    .bind(user_id)
    .bind(key)
    .fetch_all(pool)
    .await?;
    for t in tags {
        if merged.len() >= MAX_TAGS_PER_ITEM {
            break;
        }
        if !merged.iter().any(|m| m.to_lowercase() == t.to_lowercase()) {
            merged.push(t.clone());
        }
    }
    crate::my_library::set_tags(pool, user_id, key, &merged, MAX_TAGGED_ITEMS).await?;
    Ok(())
}

/// 自分が取り込んだものの経緯（キーごと、古い順）。
pub async fn origins_for(
    pool: &SqlitePool,
    user_id: i64,
) -> sqlx::Result<Vec<(String, Vec<PaperOrigin>)>> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT item_key, ai, purpose, imported_at FROM paper_origins WHERE user_id = ?
         ORDER BY item_key, imported_at, ai, purpose",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<(String, Vec<PaperOrigin>)> = Vec::new();
    for (key, ai, purpose, imported_at) in rows {
        let origin = PaperOrigin {
            ai,
            purpose,
            imported_at,
        };
        match out.last_mut() {
            Some((k, list)) if *k == key => list.push(origin),
            _ => out.push((key, vec![origin])),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use paper_reader_shared::ai_import::{ImportPaper, check_manifest};

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for (id, name) in [(1, "alice"), (2, "bob")] {
            sqlx::query(
                "INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (?, ?, 'x', 0, 0)",
            )
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool
    }

    fn manifest(papers: Vec<ImportPaper>) -> CheckedManifest {
        check_manifest(&ImportManifest {
            ai: "Claude Code".into(),
            purpose: "3D プリンターの技術調査".into(),
            papers,
            lineage: String::new(),
        })
        .unwrap()
    }

    fn paper(id: &str, tags: &[&str], note: &str) -> ImportPaper {
        ImportPaper {
            id: id.into(),
            title: format!("Paper {id}"),
            authors: vec!["A".into()],
            tags: tags.iter().map(|t| t.to_string()).collect(),
            note: note.into(),
            pdf: String::new(),
        }
    }

    const PDF: &[u8] = b"%PDF-1.4\n1 0 obj << >> endobj\n%%EOF\n";

    #[tokio::test]
    async fn tokens_are_hashed_listed_used_and_revoked() {
        let pool = pool().await;
        let created = create_token(&pool, 1, " Claude Code ").await.unwrap();
        assert!(created.token.starts_with("yomu_"));
        assert_eq!(created.info.label, "Claude Code");
        // DB には中身を置かない
        let stored: String = sqlx::query_scalar("SELECT token_hash FROM import_tokens")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_ne!(stored, created.token);
        let user = user_by_token(&pool, &created.token).await.unwrap().unwrap();
        assert_eq!(user.id, 1);
        assert!(user_by_token(&pool, "yomu_wrong").await.unwrap().is_none());
        let list = list_tokens(&pool, 1).await.unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].last_used_at.is_some());
        // ほかの人は消せない
        delete_token(&pool, 2, created.info.id).await.unwrap();
        assert!(
            user_by_token(&pool, &created.token)
                .await
                .unwrap()
                .is_some()
        );
        delete_token(&pool, 1, created.info.id).await.unwrap();
        assert!(
            user_by_token(&pool, &created.token)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn tokens_are_capped_per_user() {
        let pool = pool().await;
        for _ in 0..paper_reader_shared::ai_import::MAX_IMPORT_TOKENS {
            create_token(&pool, 1, "x").await.unwrap();
        }
        assert!(create_token(&pool, 1, "x").await.is_err());
        assert!(create_token(&pool, 2, "x").await.is_ok());
    }

    #[test]
    fn bearer_tokens_are_read_only_in_our_shape() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer yomu_abcDEF-_123".parse().unwrap());
        assert_eq!(bearer_token(&h).as_deref(), Some("yomu_abcDEF-_123"));
        for bad in [
            "Basic yomu_abc",
            "Bearer other",
            "Bearer yomu_a b",
            "Bearer ",
        ] {
            let mut h = HeaderMap::new();
            h.insert("authorization", bad.parse().unwrap());
            assert_eq!(bearer_token(&h), None, "{bad}");
        }
        assert_eq!(bearer_token(&HeaderMap::new()), None);
    }

    #[tokio::test]
    async fn import_adds_papers_merges_tags_keeps_notes_and_records_origin() {
        let pool = pool().await;
        // 前からあるタグとメモ
        crate::my_library::set_tags(&pool, 1, "2301.00001", &["既存".into()], 100)
            .await
            .unwrap();
        crate::notes::upsert(&pool, 1, "2301.00001", "前のメモ", false, 1)
            .await
            .unwrap();
        let checked = manifest(vec![
            paper("https://arxiv.org/abs/2301.00001v2", &["3DP"], "新しいメモ"),
            paper("2301.00002", &["材料"], "メモ 2"),
            paper("bad id", &[], ""),
        ]);
        let r = import(&pool, 1, 1 << 30, checked, HashMap::new())
            .await
            .unwrap();
        assert_eq!(r.imported, 2);
        assert_eq!(
            r.items.iter().map(|i| i.ok).collect::<Vec<_>>(),
            vec![true, true, false]
        );
        let items = crate::my_library::list_items(&pool, 1).await.unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.paper_id.as_str()).collect();
        assert!(ids.contains(&"2301.00001") && ids.contains(&"2301.00002"));
        let (_, item_tags) = crate::my_library::list_tags(&pool, 1).await.unwrap();
        let tags_of = |k: &str| {
            item_tags
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, t)| t.clone())
                .unwrap_or_default()
        };
        assert_eq!(tags_of("2301.00001"), vec!["既存", "3DP"]);
        // メモは前からあれば残す。無ければ入れる
        let body: String = sqlx::query_scalar(
            "SELECT body FROM paper_notes WHERE user_id = 1 AND item_key = '2301.00001'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(body, "前のメモ");
        let origins = origins_for(&pool, 1).await.unwrap();
        assert_eq!(origins.len(), 2);
        assert_eq!(origins[0].1[0].ai, "Claude Code");
        assert_eq!(origins[0].1[0].purpose, "3D プリンターの技術調査");
        // タグを外しても経緯は消えない
        crate::my_library::set_tags(&pool, 1, "2301.00002", &[], 100)
            .await
            .unwrap();
        assert_eq!(origins_for(&pool, 1).await.unwrap().len(), 2);
        // ほかの人には入らない
        assert!(origins_for(&pool, 2).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn pdfs_from_the_zip_become_own_pdfs() {
        let pool = pool().await;
        let checked = manifest(vec![
            ImportPaper {
                pdf: "scan.pdf".into(),
                ..paper("", &["スキャン"], "")
            },
            ImportPaper {
                pdf: "missing.pdf".into(),
                ..paper("", &[], "")
            },
            ImportPaper {
                pdf: "fake.pdf".into(),
                ..paper("", &[], "")
            },
        ]);
        let pdfs = HashMap::from([
            ("scan.pdf".to_string(), PDF.to_vec()),
            ("fake.pdf".to_string(), b"not a pdf".to_vec()),
        ]);
        let r = import(&pool, 1, 1 << 30, checked, pdfs).await.unwrap();
        assert_eq!(
            r.items.iter().map(|i| i.ok).collect::<Vec<_>>(),
            vec![true, false, false]
        );
        assert!(r.items[0].message.starts_with("pdf:"));
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pdf_docs WHERE user_id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            origins_for(&pool, 1).await.unwrap()[0].0,
            r.items[0].message
        );
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in files {
                z.start_file(*name, opts).unwrap();
                z.write_all(data).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[tokio::test]
    async fn a_lineage_xml_becomes_a_chart_and_bad_xml_is_reported_without_losing_papers() {
        let pool = pool().await;
        let mut checked = manifest(vec![paper("2301.00001", &[], "")]);
        checked.lineage = Some(paper_reader_shared::lineage::TEMPLATE_XML.to_string());
        let r = import(&pool, 1, 1 << 30, checked, HashMap::new())
            .await
            .unwrap();
        let l = r.lineage.unwrap();
        assert!(l.ok, "{}", l.message);
        assert_eq!(l.title, "視覚ナビゲーション基盤モデルの系統図");
        let alice = crate::groups::tests::user(1, false);
        let charts = crate::lineage::list_charts(&pool, &alice).await.unwrap();
        assert_eq!(charts.len(), 1);
        assert_eq!(Some(charts[0].id), l.id);
        // 壊れた XML: 論文は入り、系統図は理由つきで断る
        let mut checked = manifest(vec![paper("2301.00002", &[], "")]);
        checked.lineage = Some("<lineage title='x'>".into());
        let r = import(&pool, 1, 1 << 30, checked, HashMap::new())
            .await
            .unwrap();
        assert_eq!(r.imported, 1);
        let l = r.lineage.unwrap();
        assert!(!l.ok && l.id.is_none());
        assert!(l.message.contains("XML"), "{}", l.message);
        assert_eq!(
            crate::lineage::list_charts(&pool, &alice)
                .await
                .unwrap()
                .len(),
            1
        );
        // XML が無ければ結果も無い
        let r = import(
            &pool,
            1,
            1 << 30,
            manifest(vec![paper("2301.00003", &[], "")]),
            HashMap::new(),
        )
        .await
        .unwrap();
        assert!(r.lineage.is_none());
    }

    #[test]
    fn zip_reads_lineage_xml_when_the_manifest_has_none() {
        let manifest = br#"{"ai":"ChatGPT","purpose":"p","papers":[]}"#;
        let xml = paper_reader_shared::lineage::TEMPLATE_XML.as_bytes();
        let (m, _) = read_zip(
            &zip_of(&[("manifest.json", manifest), ("lineage.xml", xml)]),
            1 << 20,
            1 << 20,
        )
        .unwrap();
        assert_eq!(m.lineage, paper_reader_shared::lineage::TEMPLATE_XML);
        // manifest の lineage があればそちらを使う
        let manifest =
            br#"{"ai":"ChatGPT","purpose":"p","papers":[],"lineage":"<lineage title='m'/>"}"#;
        let (m, _) = read_zip(
            &zip_of(&[("lineage.xml", xml), ("manifest.json", manifest)]),
            1 << 20,
            1 << 20,
        )
        .unwrap();
        assert_eq!(m.lineage, "<lineage title='m'/>");
    }

    #[test]
    fn zip_gives_the_manifest_and_plain_pdfs() {
        let manifest = br#"{"ai":"ChatGPT","purpose":"p","papers":[{"pdf":"a.pdf","title":"A"}]}"#;
        let z = zip_of(&[
            ("manifest.json", manifest),
            ("a.pdf", PDF),
            ("notes.txt", b"ignored"),
            ("dir/b.pdf", PDF),
        ]);
        let (m, pdfs) = read_zip(&z, 1 << 20, 1 << 20).unwrap();
        assert_eq!(m.ai, "ChatGPT");
        assert_eq!(pdfs.keys().collect::<Vec<_>>(), vec!["a.pdf"]);
    }

    #[test]
    fn zip_limits_are_enforced() {
        assert!(read_zip(b"not a zip", 1 << 20, 1 << 20).is_err());
        // manifest.json が無い
        assert!(read_zip(&zip_of(&[("a.pdf", PDF)]), 1 << 20, 1 << 20).is_err());
        // 1 つのファイル・合計が大きすぎる（展開した大きさで数える）
        let big = vec![b'a'; 4096];
        let manifest = br#"{"ai":"x","purpose":"p","papers":[]}"#;
        assert!(
            read_zip(
                &zip_of(&[("manifest.json", manifest), ("a.pdf", &big)]),
                1024,
                1 << 20
            )
            .is_err()
        );
        assert!(
            read_zip(
                &zip_of(&[
                    ("manifest.json", manifest),
                    ("a.pdf", &big),
                    ("b.pdf", &big)
                ]),
                1 << 20,
                6000
            )
            .is_err()
        );
    }
}
