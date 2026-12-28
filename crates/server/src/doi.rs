//! DOI から論文を引く（`GET /api/doi?doi=`）、無料で読める版の PDF を取り込む（`POST /api/doi/import`）。
//!
//! - 引く先は api.openalex.org（OPENALEX_SEARCH=false なら使わない）と、UNPAYWALL_EMAIL があれば api.unpaywall.org。どちらも固定の宛先
//! - 出版社のページや無料の版の URL は画面に出すだけ。サーバーが PDF を取りに行くのは ALLOWED_HOSTS のサイトだけ（SSRF 対策）

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use paper_reader_shared::biblio::{Biblio, BiblioKind, DoiInfo, DoiQuery, clean_doi};
use paper_reader_shared::pdf::PdfItem;
use paper_reader_shared::{SearchItem, SearchResponse};
use serde_json::Value;
use url::Url;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult, json_body};

const OPENALEX_URL: &str = "https://api.openalex.org/works";
const UNPAYWALL_URL: &str = "https://api.unpaywall.org/v2/";

/// 引いた結果と、画面に出さない PDF の URL。
struct Found {
    info: DoiInfo,
    item: SearchItem,
    pdf_url: String,
}

async fn lookup(state: &AppState, doi: &str) -> AppResult<Found> {
    if !state.config.openalex_search {
        return Err(AppError::BadRequest(
            "DOI から探す機能（OpenAlex）はWebアプリのアドミンが無効にしています".into(),
        ));
    }
    let mut url = Url::parse(OPENALEX_URL).map_err(|e| AppError::Internal(e.into()))?;
    url.query_pairs_mut()
        .append_pair("filter", &format!("doi:{}", filter_value(doi)?))
        .append_pair("per-page", "1");
    let body = crate::openalex::fetch(&state.openalex_http, url).await?;
    let v: Value = serde_json::from_slice(&body)
        .map_err(|_| AppError::Upstream("OpenAlex の応答を解釈できません".into()))?;
    let work = v
        .pointer("/results/0")
        .ok_or_else(|| AppError::NotFound(format!("DOI {doi} の論文が見つかりませんでした")))?;
    let mut found = parse(work, doi)
        .ok_or_else(|| AppError::Upstream("OpenAlex の応答を解釈できません".into()))?;
    if found.info.oa_url.is_empty()
        && let Some((page, pdf)) = unpaywall(state, doi).await
    {
        found.info.oa_url = page;
        found.pdf_url = pdf;
    }
    found.info.importable = importable(&found.pdf_url, &state.config.allowed_hosts);
    found.item.oa_link = found.info.oa_url.clone();
    found.item.importable = found.info.importable;
    Ok(found)
}

/// OpenAlex の filter に入れてよい DOI か（`,` と `|` は区切りの意味を持つ）。
fn filter_value(doi: &str) -> AppResult<&str> {
    if doi.contains([',', '|']) {
        return Err(AppError::BadRequest("この形の DOI は探せません".into()));
    }
    Ok(doi)
}

fn https(v: Option<&Value>) -> String {
    v.and_then(Value::as_str)
        .filter(|u| u.starts_with("https://"))
        .unwrap_or_default()
        .to_string()
}

fn parse(w: &Value, doi: &str) -> Option<Found> {
    let mut item = crate::openalex::parse_work(w)?;
    let text = |p: &str| w.pointer(p).and_then(Value::as_str).unwrap_or_default();
    let pages = match (text("/biblio/first_page"), text("/biblio/last_page")) {
        (a, b) if a == b || b.is_empty() => a.to_string(),
        (a, b) => format!("{a}-{b}"),
    };
    let biblio = Biblio {
        kind: match text("/type") {
            "preprint" => BiblioKind::Preprint,
            "report" => BiblioKind::Report,
            _ => BiblioKind::Article,
        },
        title: item.title.clone(),
        authors: item.authors.clone(),
        venue: text("/primary_location/source/display_name").to_string(),
        year: item.published.chars().take(4).collect(),
        volume: text("/biblio/volume").to_string(),
        issue: text("/biblio/issue").to_string(),
        pages,
        doi: doi.to_string(),
        number: String::new(),
        url: format!("https://doi.org/{doi}"),
    }
    .cleaned();
    let pdf_url = https(w.pointer("/best_oa_location/pdf_url"));
    let page = https(w.pointer("/best_oa_location/landing_page_url"));
    item.doi = doi.to_string();
    Some(Found {
        info: DoiInfo {
            biblio,
            summary: item.summary.clone(),
            paper_id: item.id.clone(),
            oa_url: if pdf_url.is_empty() {
                page
            } else {
                pdf_url.clone()
            },
            importable: false,
        },
        item,
        pdf_url,
    })
}

/// Unpaywall で無料の版を探す（ページの URL と PDF の URL）。失敗しても引いた結果は返す。
async fn unpaywall(state: &AppState, doi: &str) -> Option<(String, String)> {
    let email = state.config.unpaywall_email.as_deref()?;
    let mut url = Url::parse(UNPAYWALL_URL).ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().push(doi);
    url.query_pairs_mut().append_pair("email", email);
    let body = crate::openalex::fetch(&state.openalex_http, url)
        .await
        .inspect_err(|e| tracing::info!(error = %e, "unpaywall lookup failed"))
        .ok()?;
    let v: Value = serde_json::from_slice(&body).ok()?;
    let pdf = https(v.pointer("/best_oa_location/url_for_pdf"));
    let page = https(v.pointer("/best_oa_location/url"));
    let shown = if page.is_empty() { pdf.clone() } else { page };
    (!shown.is_empty()).then_some((shown, pdf))
}

fn importable(pdf_url: &str, allowed_hosts: &[String]) -> bool {
    Url::parse(pdf_url).is_ok_and(|u| crate::arxiv::validate_url(&u, allowed_hosts).is_ok())
}

fn valid(doi: &str) -> AppResult<String> {
    clean_doi(doi)
        .ok_or_else(|| AppError::BadRequest("DOI の形が違います（例: 10.1038/nature14539）".into()))
}

/// `GET /api/doi?doi=`
pub async fn get_doi(
    State(state): State<AppState>,
    _user: CurrentUser,
    query: Result<Query<DoiQuery>, QueryRejection>,
) -> AppResult<Json<DoiInfo>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("doi を指定してください".into()))?;
    Ok(Json(lookup(&state, &valid(&q.doi)?).await?.info))
}

/// 検索の欄に DOI を入れたとき（結果はその 1 件）。
pub async fn search_one(state: &AppState, doi: &str) -> AppResult<SearchResponse> {
    let found = lookup(state, doi).await?;
    Ok(SearchResponse {
        total: 1,
        start: 0,
        items: vec![found.item],
    })
}

/// `POST /api/doi/import` body: `{ doi }` — 無料で読める版の PDF を自分の PDF に加え、書誌も付ける。
pub async fn post_import(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<DoiQuery>, JsonRejection>,
) -> AppResult<Json<PdfItem>> {
    let doi = valid(&json_body(body)?.doi)?;
    let found = lookup(&state, &doi).await?;
    if !found.info.importable {
        return Err(AppError::BadRequest(
            "この論文の PDF は、サーバーからは取り込めません。論文のページで PDF を保存し、「PDF」からアップロードしてください".into(),
        ));
    }
    let title = crate::pdfs::clean_title(&found.info.biblio.title);
    let item =
        crate::preprints::import_open_pdf(&state, user.id, &found.pdf_url, &title, &doi).await?;
    let key = paper_reader_shared::mylib::pdf_tag_key(&item.share_key);
    crate::biblio::save(&state.db, user.id, &key, &found.info.biblio).await?;
    crate::audit::note(format!("DOI {doi}: {title}"));
    Ok(Json(item))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_biblio_and_open_access() {
        let w: Value = serde_json::from_str(
            r#"{"doi":"https://doi.org/10.1038/x1","display_name":"Deep  learning","publication_date":"2015-05-27","type":"review",
                "biblio":{"volume":"521","issue":"7553","first_page":"436","last_page":"444"},
                "authorships":[{"author":{"display_name":"Yann LeCun"}}],
                "primary_location":{"landing_page_url":"https://doi.org/10.1038/x1","source":{"display_name":"Nature"}},
                "best_oa_location":{"landing_page_url":"http://insecure.example","pdf_url":"https://arxiv.org/pdf/1.pdf"}}"#,
        )
        .unwrap();
        let f = parse(&w, "10.1038/x1").unwrap();
        assert_eq!(f.info.biblio.pages, "436-444");
        assert_eq!(f.info.biblio.venue, "Nature");
        assert_eq!(f.info.biblio.year, "2015");
        assert_eq!(f.info.oa_url, "https://arxiv.org/pdf/1.pdf");
        assert!(filter_value("10.1/a|b").is_err());
    }

    #[test]
    fn imports_only_from_allowed_hosts() {
        let hosts = vec!["arxiv.org".to_string()];
        assert!(importable("https://arxiv.org/pdf/1706.03762", &hosts));
        for u in [
            "https://evil.example/a.pdf",
            "http://arxiv.org/a.pdf",
            "https://127.0.0.1/a",
            "",
        ] {
            assert!(!importable(u, &hosts), "{u}");
        }
    }
}
