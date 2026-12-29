//! 見た論文の一覧（`/api/papers`）と、論文の図のキャッシュ（`/api/paper-asset`）。
//!
//! 図は arXiv の HTML 版の画像を、サーバー経由で配信して SQLite に保存する。2 回目からは arXiv にアクセスしない。
//! 取得先は /api/paper と同じく ALLOWED_HOSTS の https に限り、さらに `/html/` 以下（論文の HTML 版）に限る。

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use paper_reader_shared::cleanup::{DeletePapersRequest, DeletePapersResponse, MAX_DELETE_PAPERS};
use paper_reader_shared::{DeletePaperQuery, RecentPaper, RecentPapersResponse};
use serde::Deserialize;
use url::Url;

use crate::AppState;
use crate::arxiv;
use crate::db;
use crate::error::json_body;
use crate::error::{AppError, AppResult};

/// 一覧で返す最大件数
const LIST_LIMIT: i64 = 300;
/// 整理の画面（`?all=true`。#118）で返す最大件数。あまり開いていない古い論文まで出す
const ALL_LIMIT: i64 = 5000;
/// 図 1 枚の上限サイズ
const MAX_ASSET_BYTES: usize = 15 * 1024 * 1024;
/// 図を配信するパス
pub const ASSET_PATH: &str = "/api/paper-asset";

#[derive(Debug, Default, Deserialize)]
pub struct PapersQuery {
    #[serde(default)]
    pub all: bool,
}

pub async fn get_papers(
    State(state): State<AppState>,
    user: crate::auth::CurrentUser,
    query: Result<Query<PapersQuery>, QueryRejection>,
) -> AppResult<Json<RecentPapersResponse>> {
    let Query(q) = query.map_err(|e| AppError::BadRequest(format!("クエリが不正です: {e}")))?;
    let limit = if q.all { ALL_LIMIT } else { LIST_LIMIT };
    let papers = db::list_visits(&state.db, user.id, limit * 2)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let mut papers = merge_versions(papers);
    papers.truncate(limit as usize);
    let bookmarked = db::bookmarked_papers(&state.db, user.id)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    for p in &mut papers {
        p.bookmarked = bookmarked.iter().any(|b| b == arxiv::base_id(&p.id));
    }
    let cache = db::cache_stats(&state.db)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Json(RecentPapersResponse { papers, cache }))
}

pub async fn delete_paper(
    State(state): State<AppState>,
    user: crate::auth::CurrentUser,
    query: Result<Query<DeletePaperQuery>, QueryRejection>,
) -> AppResult<StatusCode> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("id を指定してください".into()))?;
    let id = q.id.trim();
    if !is_valid_paper_id(id) {
        return Err(AppError::BadRequest("論文 ID が不正です".into()));
    }
    let deleted = db::delete_visit(&state.db, user.id, id, q.purge)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound("その論文は一覧にありません".into()))
    }
}

/// `POST /api/papers/delete` — 選んだ論文をまとめて見た論文から外す（#118）。
pub async fn post_delete(
    State(state): State<AppState>,
    user: crate::auth::CurrentUser,
    body: Result<Json<DeletePapersRequest>, JsonRejection>,
) -> AppResult<Json<DeletePapersResponse>> {
    let req = json_body(body)?;
    let ids = check_delete_ids(&req.ids)?;
    let deleted = db::delete_visits(&state.db, user.id, &ids, req.purge)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Json(DeletePapersResponse { deleted }))
}

/// まとめて外す論文の ID を確かめ、空白と重なりを除く。
pub fn check_delete_ids(ids: &[String]) -> AppResult<Vec<String>> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("論文を選んでください".into()));
    }
    if ids.len() > MAX_DELETE_PAPERS {
        return Err(AppError::BadRequest(format!(
            "一度に外せるのは {MAX_DELETE_PAPERS} 件までです"
        )));
    }
    let mut out: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids.iter().map(|id| id.trim()) {
        if !is_valid_paper_id(id) {
            return Err(AppError::BadRequest("論文 ID が不正です".into()));
        }
        if !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
    }
    Ok(out)
}

/// 論文 ID として使える文字だけか（英数字と . - /、64 文字まで。LIKE の特殊文字も含まない）。
pub fn is_valid_paper_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'/'))
}

/// 同じ論文の版違い（`2509.19480` と `2509.19480v1`）を 1 件にまとめる。
///
/// 入力は最後に開いた順。まとめた行は、最も最近開いた版の ID・タイトル・キャッシュの有無を使い、
/// 開いた回数と単語・英文の数は合計する。
pub fn merge_versions(papers: Vec<RecentPaper>) -> Vec<RecentPaper> {
    let mut out: Vec<RecentPaper> = Vec::with_capacity(papers.len());
    for p in papers {
        let base = arxiv::base_id(&p.id).to_string();
        match out.iter_mut().find(|q| arxiv::base_id(&q.id) == base) {
            Some(q) => {
                q.open_count += p.open_count;
                q.word_count += p.word_count;
                q.sentence_count += p.sentence_count;
                for (sum, n) in q.recent_opens.iter_mut().zip(p.recent_opens) {
                    *sum += n;
                }
                q.cached |= p.cached && q.id == p.id;
            }
            None => out.push(p),
        }
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct AssetQuery {
    pub url: String,
}

pub async fn get_asset(
    State(state): State<AppState>,
    query: Result<Query<AssetQuery>, QueryRejection>,
) -> AppResult<Response> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("url を指定してください".into()))?;
    let url = validate_asset_url(&q.url, &state.config.allowed_hosts)?;

    if let Some((content_type, data)) = db::get_asset(&state.db, url.as_str())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
    {
        return Ok(asset_response(&content_type, data));
    }

    let (content_type, data) = fetch_asset(&state.http, url.clone()).await?;
    let paper_id = arxiv::extract_arxiv_id(&url)
        .map(|id| arxiv::base_id(&id).to_string())
        .unwrap_or_default();
    if let Err(e) = db::put_asset(&state.db, url.as_str(), &paper_id, &content_type, &data).await {
        // キャッシュの失敗は表示を妨げない
        tracing::warn!(error = %e, "failed to cache paper asset");
    }
    Ok(asset_response(&content_type, data))
}

/// 取得してよい図の URL か（https・許可ホスト・論文の HTML 版の下）。
pub fn validate_asset_url(input: &str, allowed_hosts: &[String]) -> AppResult<Url> {
    let url = Url::parse(input).map_err(|_| AppError::BadRequest("URL が不正です".into()))?;
    arxiv::validate_url(&url, allowed_hosts).map_err(|e| AppError::BadRequest(e.to_string()))?;
    // arXiv は HTML 版（/html/）の下、bioRxiv・medRxiv は論文の置き場（/content/）の下
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let prefix = if matches!(host, "biorxiv.org" | "medrxiv.org") {
        "/content/"
    } else {
        "/html/"
    };
    if !url.path().starts_with(prefix) || url.query().is_some() {
        return Err(AppError::BadRequest(
            "論文の HTML 版の図だけを取得できます".into(),
        ));
    }
    Ok(url)
}

async fn fetch_asset(client: &reqwest::Client, url: Url) -> AppResult<(String, Vec<u8>)> {
    let mut resp = client.get(url).send().await.map_err(|e| {
        if e.is_timeout() {
            AppError::UpstreamTimeout("arXiv から図を取得できませんでした（タイムアウト）".into())
        } else {
            AppError::Upstream(format!("arXiv から図を取得できませんでした: {e}"))
        }
    })?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(AppError::NotFound("図が見つかりません".into()));
    }
    if !status.is_success() {
        return Err(AppError::Upstream(format!(
            "arXiv から図を取得できませんでした（HTTP {}）",
            status.as_u16()
        )));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !content_type.starts_with("image/") {
        return Err(AppError::BadRequest("画像ではありません".into()));
    }
    if resp
        .content_length()
        .is_some_and(|n| n as usize > MAX_ASSET_BYTES)
    {
        return Err(AppError::Upstream("図が大きすぎます".into()));
    }
    let mut data = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| AppError::Upstream(format!("図の受信に失敗しました: {e}")))?
    {
        if data.len() + chunk.len() > MAX_ASSET_BYTES {
            return Err(AppError::Upstream("図が大きすぎます".into()));
        }
        data.extend_from_slice(&chunk);
    }
    Ok((content_type, data))
}

fn asset_response(content_type: &str, data: Vec<u8>) -> Response {
    let mut resp = data.into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=2592000"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // SVG などを直接開かれてもスクリプトが動かないようにする
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
    resp
}

/// 無害化済みの論文 HTML の `<img src="https://arxiv.org/html/...">` を、サーバー経由（図のキャッシュ）に書き換える。
///
/// ammonia の出力（属性は `"` で囲まれ、`&` は `&amp;`）を前提にする。許可ホスト以外の画像はそのまま。
pub fn proxy_images(html: &str, allowed_hosts: &[String]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(tag_start) = rest.find("<img") {
        let Some(tag_len) = rest[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + tag_len;
        out.push_str(&rest[..tag_start]);
        out.push_str(&rewrite_img_tag(&rest[tag_start..tag_end], allowed_hosts));
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

fn rewrite_img_tag(tag: &str, allowed_hosts: &[String]) -> String {
    let Some(attr) = tag.find(" src=\"") else {
        return tag.to_string();
    };
    let value_start = attr + " src=\"".len();
    let Some(value_len) = tag[value_start..].find('"') else {
        return tag.to_string();
    };
    let value_end = value_start + value_len;
    let original = tag[value_start..value_end].replace("&amp;", "&");
    if validate_asset_url(&original, allowed_hosts).is_err() {
        return tag.to_string();
    }
    let encoded: String = url::form_urlencoded::byte_serialize(original.as_bytes()).collect();
    format!(
        "{}{ASSET_PATH}?url={encoded}{}",
        &tag[..value_start],
        &tag[value_end..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::SqlitePool;

    fn hosts() -> Vec<String> {
        vec!["arxiv.org".into(), "www.arxiv.org".into()]
    }

    #[test]
    fn asset_urls() {
        assert!(validate_asset_url("https://arxiv.org/html/1706.03762v7/x1.png", &hosts()).is_ok());
        for bad in [
            "http://arxiv.org/html/1706.03762v7/x1.png",
            "https://evil.example/html/x.png",
            "https://arxiv.org/abs/1706.03762",
            "https://arxiv.org/html/x.png?a=b",
            "https://127.0.0.1/html/x.png",
            "https://user@arxiv.org/html/x.png",
            "not a url",
        ] {
            assert!(validate_asset_url(bad, &hosts()).is_err(), "{bad}");
        }
    }

    #[test]
    fn rxiv_asset_urls() {
        let hosts: Vec<String> = vec!["arxiv.org".into(), "www.biorxiv.org".into()];
        assert!(
            validate_asset_url(
                "https://www.biorxiv.org/content/biorxiv/early/2024/01/17/2024.01.15.575123/F1.large.jpg",
                &hosts
            )
            .is_ok()
        );
        // bioRxiv は /content/ の下だけ、arXiv は /html/ の下だけ
        assert!(validate_asset_url("https://www.biorxiv.org/html/x.png", &hosts).is_err());
        assert!(validate_asset_url("https://arxiv.org/content/x.png", &hosts).is_err());
        // 許可していないホスト
        assert!(validate_asset_url("https://www.medrxiv.org/content/x.png", &hosts).is_err());
    }

    #[test]
    fn images_are_proxied() {
        let html = r#"<p>a</p><img src="https://arxiv.org/html/1706.03762v7/x1.png" alt="Fig &amp; 1"><img alt="b" src="https://evil.example/x.png"><img src="https://arxiv.org/html/2301.00001v1/x2.png?x=1&amp;y=2">tail"#;
        let out = proxy_images(html, &hosts());
        assert!(
            out.contains(r#"<img src="/api/paper-asset?url=https%3A%2F%2Farxiv.org%2Fhtml%2F1706.03762v7%2Fx1.png" alt="Fig &amp; 1">"#),
            "{out}"
        );
        // 許可ホスト以外・クエリ付きはそのまま
        assert!(out.contains(r#"src="https://evil.example/x.png""#));
        assert!(out.contains(r#"x2.png?x=1&amp;y=2""#));
        assert!(out.starts_with("<p>a</p>") && out.ends_with("tail"));
        // img が無ければ変わらない
        assert_eq!(proxy_images("<p>x</p>", &hosts()), "<p>x</p>");
    }

    fn paper(id: &str, t: i64, words: i64) -> RecentPaper {
        RecentPaper {
            id: id.into(),
            title: format!("title {id}"),
            source_url: String::new(),
            last_opened_at: t,
            open_count: 1,
            word_count: words,
            sentence_count: 1,
            cached: true,
            bookmarked: false,
            recent_opens: [1, 2, 3],
        }
    }

    #[test]
    fn versions_are_merged() {
        let merged = merge_versions(vec![
            paper("2509.19480", 30, 25),
            paper("1706.03762", 20, 1),
            paper("2509.19480v1", 10, 11),
        ]);
        let ids: Vec<_> = merged.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["2509.19480", "1706.03762"]);
        assert_eq!(
            (
                merged[0].open_count,
                merged[0].word_count,
                merged[0].sentence_count
            ),
            (2, 36, 2)
        );
        // 直近の回数も版違いを合計する（#118）
        assert_eq!(merged[0].recent_opens, [2, 4, 6]);
    }

    #[test]
    fn base_ids() {
        assert_eq!(arxiv::base_id("1706.03762v7"), "1706.03762");
        assert_eq!(arxiv::base_id("1706.03762"), "1706.03762");
        assert_eq!(arxiv::base_id("hep-th/9901001v2"), "hep-th/9901001");
    }

    use crate::test_db::empty as test_pool;

    async fn open_at(pool: &SqlitePool, uid: i64, id: &str, at: i64) {
        db::record_visit_at(
            pool,
            uid,
            &db::Visit {
                paper_id: id,
                title: id,
                source_url: "",
            },
            at,
        )
        .await
        .unwrap();
    }

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    #[tokio::test]
    async fn recent_opens_count_only_the_days_in_each_period() {
        let pool = test_pool().await;
        for days_ago in [0, 0, 10, 60, 200] {
            open_at(&pool, 1, "2401.00001", NOW - days_ago * DAY).await;
        }
        open_at(&pool, 2, "2401.00001", NOW).await;
        let v = db::list_visits_at(&pool, 1, 10, NOW).await.unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].recent_opens, [2, 3, 4]);
        assert_eq!(v[0].open_count, 5);
    }

    #[tokio::test]
    async fn bulk_delete_removes_versions_bookmarks_and_counts_of_that_user_only() {
        let pool = test_pool().await;
        for id in ["2401.00001", "2401.00001v2", "2401.00002", "pdf-3"] {
            open_at(&pool, 1, id, NOW).await;
        }
        open_at(&pool, 2, "2401.00001", NOW).await;
        let ids = ["2401.00001v2".to_string(), "pdf-3".to_string()];
        assert_eq!(db::delete_visits(&pool, 1, &ids, false).await.unwrap(), 2);
        let left = db::list_visits_at(&pool, 1, 10, NOW).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "2401.00002");
        // ほかの人の一覧は変わらない
        assert_eq!(
            db::list_visits_at(&pool, 2, 10, NOW).await.unwrap()[0].recent_opens,
            [1, 1, 1]
        );
        // 開き直したら 1 回から数える
        open_at(&pool, 1, "2401.00001", NOW).await;
        let v = db::list_visits_at(&pool, 1, 10, NOW).await.unwrap();
        let again = v.iter().find(|p| p.id == "2401.00001").unwrap();
        assert_eq!(again.recent_opens, [1, 1, 1]);
    }

    #[test]
    fn bulk_delete_request_is_checked() {
        let ok = check_delete_ids(&[" 2401.1 ".into(), "pdf-3".into(), "2401.1".into()]).unwrap();
        assert_eq!(ok, ["2401.1", "pdf-3"]);
        assert!(check_delete_ids(&[]).is_err());
        assert!(check_delete_ids(&["2401%".into()]).is_err());
        let many = vec!["2401.1".to_string(); paper_reader_shared::cleanup::MAX_DELETE_PAPERS + 1];
        assert!(check_delete_ids(&many).is_err());
    }

    #[tokio::test]
    async fn purge_keeps_what_someone_else_still_reads() {
        let pool = test_pool().await;
        let cached = |pool: SqlitePool| async move {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_assets")
                .fetch_one(&pool)
                .await
                .unwrap();
            n
        };
        sqlx::query("INSERT INTO paper_assets (url, paper_id, content_type, data, fetched_at) VALUES ('u', '2401.00001', 'image/png', x'00', 0)")
            .execute(&pool)
            .await
            .unwrap();
        // 見ていない人は消せず、あるかどうかも分からない
        assert!(
            !db::delete_visit(&pool, 3, "2401.00001", true)
                .await
                .unwrap()
        );
        assert_eq!(cached(pool.clone()).await, 1);
        open_at(&pool, 1, "2401.00001", NOW).await;
        open_at(&pool, 2, "2401.00001v2", NOW).await;
        assert!(
            db::delete_visit(&pool, 1, "2401.00001", true)
                .await
                .unwrap()
        );
        assert_eq!(cached(pool.clone()).await, 1);
        // 最後の 1 人が外したら消える
        assert!(
            db::delete_visit(&pool, 2, "2401.00001", true)
                .await
                .unwrap()
        );
        assert_eq!(cached(pool.clone()).await, 0);
    }
}
