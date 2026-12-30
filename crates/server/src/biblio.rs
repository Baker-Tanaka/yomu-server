//! 書誌（`/api/biblio`）と、文献管理ソフトとの受け渡し（`/api/export/references`・`/api/import/references`）。

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::response::Response;
use paper_reader_shared::biblio::{
    Biblio, BiblioKind, BiblioPut, ReferencesResult, parse_references, to_bibtex, to_ris,
};
use paper_reader_shared::library::arxiv_id_in_input;
use paper_reader_shared::mylib::{MAX_MY_LIBRARY, article_key, normalize_article_url};
use paper_reader_shared::pdf::is_share_key;
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::my_library::valid_tag_key;

#[derive(Debug, Deserialize)]
pub struct KeyQuery {
    pub key: String,
}

/// 保存してある書誌。
pub async fn load(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<Option<Biblio>> {
    let json: Option<String> =
        sqlx::query_scalar("SELECT json FROM item_biblio WHERE user_id = ? AND item_key = ?")
            .bind(user_id)
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
}

pub async fn save(pool: &SqlitePool, user_id: i64, key: &str, b: &Biblio) -> AppResult<()> {
    let json = serde_json::to_string(b).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO item_biblio (user_id, item_key, json, updated_at) VALUES (?, ?, ?, ?)
         ON CONFLICT(user_id, item_key) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(key)
    .bind(json)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

/// 著者の分からない arXiv の論文は、arXiv で引いて補う（引けなくても、分かる範囲で返す）。
async fn resolve_online(state: &AppState, user_id: i64, key: &str) -> AppResult<Biblio> {
    let mut b = resolve(&state.db, user_id, key).await?;
    if !b.authors.is_empty() || !paper_reader_shared::is_arxiv_id(key) {
        return Ok(b);
    }
    match state.searcher.lookup(&state.search_http, key).await {
        Ok(Some(found)) => {
            b.authors = found.authors;
            if b.title.is_empty() {
                b.title = found.title;
            }
        }
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "could not look up the authors"),
    }
    Ok(b)
}

/// `GET /api/biblio?key=` — 保存した書誌。無ければ分かる範囲で作る。
pub async fn get_biblio(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<KeyQuery>, QueryRejection>,
) -> AppResult<Json<Biblio>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("key を指定してください".into()))?;
    let key = valid_tag_key(&q.key).map_err(AppError::BadRequest)?;
    Ok(Json(resolve_online(&state, user.id, &key).await?))
}

/// `PUT /api/biblio` — 書誌を書く（題名が空なら消す）。
pub async fn put_biblio(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<BiblioPut>, JsonRejection>,
) -> AppResult<Json<Biblio>> {
    let req = json_body(body)?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    let b = req.biblio.cleaned();
    if b.title.is_empty() {
        sqlx::query("DELETE FROM item_biblio WHERE user_id = ? AND item_key = ?")
            .bind(user.id)
            .bind(&key)
            .execute(&state.db)
            .await?;
    } else {
        save(&state.db, user.id, &key, &b).await?;
    }
    Ok(Json(resolve(&state.db, user.id, &key).await?))
}

/// 論文 ID から分かる書誌（年・URL・種類）。
fn from_paper_id(id: &str) -> Biblio {
    let mut b = Biblio {
        kind: BiblioKind::Preprint,
        venue: paper_reader_shared::paper_source_name(id).to_string(),
        url: paper_reader_shared::paper_open_url(id),
        ..Default::default()
    };
    if paper_reader_shared::is_arxiv_id(id) {
        b.venue = format!("arXiv:{id}");
        b.doi = format!("10.48550/arxiv.{}", id.to_ascii_lowercase());
        // 新しい形の ID（YYMM.番号）だけ年が分かる
        if id.as_bytes().get(4) == Some(&b'.') {
            b.year = format!("20{}", &id[..2]);
        }
    }
    b
}

/// 書誌: 保存したもの、無ければマイライブラリ・見た論文・PDF の題名と ID から作る。
pub async fn resolve(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<Biblio> {
    if let Some(b) = load(pool, user_id, key).await? {
        return Ok(b);
    }
    let known: Option<(String, String, String)> = sqlx::query_as(
        "SELECT title, authors, url FROM my_library WHERE user_id = ? AND paper_id = ?",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    let mut b = if key.starts_with("pdf:") || key.starts_with("web:") {
        Biblio::default()
    } else {
        from_paper_id(key)
    };
    if let Some((title, authors, url)) = known {
        b.title = title;
        b.authors = serde_json::from_str(&authors).unwrap_or_default();
        if !url.is_empty() {
            b.url = url;
        }
        return Ok(b);
    }
    let title: Option<String> = match key.strip_prefix("pdf:") {
        Some(sha) => {
            sqlx::query_scalar("SELECT title FROM pdf_docs WHERE user_id = ? AND sha256 = ?")
                .bind(user_id)
                .bind(sha)
                .fetch_optional(pool)
                .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT title FROM paper_visits WHERE user_id = ?1 AND (paper_id = ?2 OR paper_id LIKE ?2 || 'v%')
                 ORDER BY last_opened_at DESC LIMIT 1",
            )
            .bind(user_id)
            .bind(key)
            .fetch_optional(pool)
            .await?
        }
    };
    b.title = title.unwrap_or_default();
    // マイライブラリに入れていなくても、ほかの所で著者を知っていれば使う
    let authors: Option<String> = sqlx::query_scalar(
        "SELECT authors FROM (
           SELECT authors FROM sheaf_papers WHERE user_id = ?1 AND item_key = ?2
           UNION ALL SELECT authors FROM library_nodes WHERE user_id = ?1 AND paper_id = ?2
           UNION ALL SELECT authors FROM read_later WHERE user_id = ?1 AND paper_id = ?2)
         WHERE authors NOT IN ('', '[]') LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    b.authors = authors
        .and_then(|a| serde_json::from_str(&a).ok())
        .unwrap_or_default();
    Ok(b)
}

#[derive(Debug, Default, Deserialize)]
pub struct ExportQuery {
    /// `bibtex`（既定）か `ris`
    #[serde(default)]
    pub format: String,
    /// 1 件だけ書き出すときの鍵。無ければマイライブラリ全部
    #[serde(default)]
    pub key: String,
    /// このタグが付いたものだけ
    #[serde(default)]
    pub tag: String,
}

/// `GET /api/export/references?format=&key=&tag=`
pub async fn get_export(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<ExportQuery>, QueryRejection>,
) -> AppResult<Response> {
    let Query(q) = query.map_err(|e| AppError::BadRequest(format!("クエリが不正です: {e}")))?;
    let keys: Vec<String> = if !q.key.is_empty() {
        vec![valid_tag_key(&q.key).map_err(AppError::BadRequest)?]
    } else {
        sqlx::query_scalar(
            "SELECT paper_id FROM my_library m WHERE user_id = ?1
               AND (?2 = '' OR EXISTS (SELECT 1 FROM paper_tags t
                    WHERE t.user_id = ?1 AND t.item_key = m.paper_id AND t.tag = ?2))
             ORDER BY added_at, paper_id",
        )
        .bind(user.id)
        .bind(q.tag.trim())
        .fetch_all(&state.db)
        .await?
    };
    let mut items = Vec::new();
    for key in &keys {
        // 1 件だけのときは、足りない著者を arXiv で補う（まとめて書き出すときは、1 件ずつ問い合わせない）
        let b = if keys.len() == 1 {
            resolve_online(&state, user.id, key).await?
        } else {
            resolve(&state.db, user.id, key).await?
        };
        if !b.title.is_empty() {
            items.push(b);
        }
    }
    if items.is_empty() {
        return Err(AppError::NotFound("書き出す文献がありません".into()));
    }
    crate::audit::note(format!("文献の書誌 {} 件", items.len()));
    Ok(if q.format == "ris" {
        crate::audit::download(
            to_ris(&items),
            "application/x-research-info-systems; charset=utf-8",
            "yomu.ris",
        )
    } else {
        crate::audit::download(
            to_bibtex(&items),
            "application/x-bibtex; charset=utf-8",
            "yomu.bib",
        )
    })
}

/// 書誌から、マイライブラリに入れる形を決める（論文 ID か、ページの URL）。
enum Place {
    Paper(String),
    Page(String),
}

fn place_of(b: &Biblio) -> Option<Place> {
    let arxiv = b
        .doi
        .strip_prefix("10.48550/arxiv.")
        .map(str::to_string)
        .or_else(|| arxiv_id_in_input(&b.url));
    if let Some(id) = arxiv.filter(|i| paper_reader_shared::is_arxiv_id(i)) {
        return Some(Place::Paper(crate::arxiv::base_id(&id).to_string()));
    }
    let url = if b.doi.is_empty() {
        b.url.clone()
    } else {
        format!("https://doi.org/{}", b.doi)
    };
    normalize_article_url(&url).ok().map(Place::Page)
}

/// `POST /api/import/references` — BibTeX・RIS の中身（文字）を読み、マイライブラリと書誌に入れる。
pub async fn post_import(
    State(state): State<AppState>,
    user: CurrentUser,
    body: String,
) -> AppResult<Json<ReferencesResult>> {
    let items = parse_references(&body).map_err(AppError::BadRequest)?;
    let mut result = ReferencesResult::default();
    for b in items {
        let Some(place) = place_of(&b) else {
            result.skipped.push(b.title);
            continue;
        };
        let (key, added) = match place {
            Place::Paper(id) => {
                let ok = crate::my_library::put_item(
                    &state.db,
                    user.id,
                    &id,
                    &b.title,
                    &b.authors,
                    MAX_MY_LIBRARY,
                )
                .await?;
                (id, ok)
            }
            Place::Page(url) => {
                let key = article_key(&url);
                let ok = crate::my_library::put_article(
                    &state.db,
                    user.id,
                    &key,
                    &b.title,
                    &url,
                    MAX_MY_LIBRARY,
                )
                .await?;
                (key, ok)
            }
        };
        if !added {
            return Err(AppError::BadRequest(format!(
                "マイライブラリがいっぱいです（上限 {MAX_MY_LIBRARY} 件）。{} 件まで登録しました",
                result.added
            )));
        }
        save(&state.db, user.id, &key, &b).await?;
        result.added += 1;
    }
    crate::audit::note(format!("文献の書誌 {} 件", result.added));
    Ok(Json(result))
}

/// ツリー・マイライブラリに入れられる鍵か。論文 ID か、自分が持っている PDF（`pdf:<共有キー>`）。
pub async fn valid_node_id(pool: &SqlitePool, user_id: i64, id: &str) -> AppResult<String> {
    let Some(sha) = pdf_sha(id) else {
        return crate::read_later::valid_openable_base_id(id).map(str::to_string);
    };
    let own: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM pdf_docs WHERE user_id = ? AND sha256 = ?")
            .bind(user_id)
            .bind(&sha)
            .fetch_optional(pool)
            .await?;
    if own.is_none() {
        return Err(AppError::NotFound(
            "その PDF は自分の PDF にありません".into(),
        ));
    }
    Ok(format!("pdf:{sha}"))
}

/// すでに入っているものを指す鍵の形を確かめる（PDF を消したあとでも外せるように、持っているかは見ない）。
pub fn valid_node_form(id: &str) -> AppResult<String> {
    match pdf_sha(id) {
        Some(sha) => Ok(format!("pdf:{sha}")),
        None => crate::read_later::valid_openable_base_id(id).map(str::to_string),
    }
}

fn pdf_sha(id: &str) -> Option<String> {
    let sha = id.trim().strip_prefix("pdf:")?.to_ascii_lowercase();
    is_share_key(&sha).then_some(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn builds_from_the_library_and_prefers_saved_values() {
        let pool = crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await;
        crate::my_library::put_item(&pool, 1, "1706.03762", "Attention", &["A B".into()], 10)
            .await
            .unwrap();
        let b = resolve(&pool, 1, "1706.03762").await.unwrap();
        assert_eq!((b.title.as_str(), b.year.as_str()), ("Attention", "2017"));
        assert_eq!(b.doi, "10.48550/arxiv.1706.03762");
        let saved = Biblio {
            title: "T".into(),
            ..Default::default()
        };
        save(&pool, 1, "1706.03762", &saved).await.unwrap();
        assert_eq!(resolve(&pool, 1, "1706.03762").await.unwrap(), saved);
        // ほかの人の書誌は使わない
        assert_eq!(resolve(&pool, 2, "1706.03762").await.unwrap().title, "");
    }

    #[test]
    fn references_go_to_a_paper_or_a_page() {
        let b = |doi: &str, url: &str| Biblio {
            doi: doi.into(),
            url: url.into(),
            ..Default::default()
        };
        assert!(
            matches!(place_of(&b("", "https://arxiv.org/abs/1706.03762v5")), Some(Place::Paper(i)) if i == "1706.03762")
        );
        assert!(
            matches!(place_of(&b("10.1038/nature14539", "")), Some(Place::Page(u)) if u == "https://doi.org/10.1038/nature14539")
        );
        assert!(place_of(&b("", "")).is_none());
    }

    #[tokio::test]
    async fn only_own_pdfs_can_be_nodes() {
        let pool = crate::test_db::with_users(&[(1, "a", false)]).await;
        let key = format!("pdf:{}", "a".repeat(64));
        assert!(valid_node_id(&pool, 1, &key).await.is_err());
        assert_eq!(valid_node_form(&key).unwrap(), key);
        assert!(valid_node_form("pdf:xyz").is_err());
        assert_eq!(
            valid_node_id(&pool, 1, "1706.03762v2").await.unwrap(),
            "1706.03762"
        );
    }

    #[tokio::test]
    async fn authors_are_found_even_when_the_paper_is_not_in_the_library() {
        let pool = crate::test_db::empty().await;
        sqlx::query("INSERT INTO sheaf_papers (sheaf_id, user_id, item_key, title, authors, added_at) VALUES (1, 1, '1706.03762', 'Attention', '[\"Ashish Vaswani\"]', 0)")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            resolve(&pool, 1, "1706.03762").await.unwrap().authors,
            ["Ashish Vaswani"]
        );
        // ほかの人のものは使わない
        assert!(
            resolve(&pool, 2, "1706.03762")
                .await
                .unwrap()
                .authors
                .is_empty()
        );
    }
}
