//! 全分野の論文検索（OpenAlex: `https://api.openalex.org/works`）。`GET /api/search?source=openalex`。
//!
//! - 宛先は api.openalex.org の固定のパスで、リダイレクトは追わない。入力は `search` のクエリ値として渡すだけ
//!   （ユーザーの入力から URL のホスト・パスを作らない）
//! - 結果の論文がこの画面で開ける（arXiv・bioRxiv・medRxiv・ChemRxiv）なら `id` にその論文 ID を入れる。
//!   開けないもの（学術誌など）は `id` を空にし、`link`（DOI などの外部ページ）だけを返す。
//!   開くときは必ず `/api/paper` が ALLOWED_HOSTS で確かめ直す
//! - 同じ検索は 10 分間メモリにキャッシュする。問い合わせの間隔は 0.2 秒以上あける（OpenAlex の目安は 1 秒 10 回まで）
//! - OPENALEX_SEARCH=false なら使わない（社内ネットで外への通信を増やしたくないとき）

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use paper_reader_shared::{
    BIORXIV_ID_PREFIX, CHEMRXIV_ID_PREFIX, MEDRXIV_ID_PREFIX, SEARCH_PAGE_SIZE, SearchItem,
    SearchResponse, SearchSort, is_arxiv_id, normalize_whitespace,
};
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::error::{AppError, AppResult};

const API_URL: &str = "https://api.openalex.org/works";
const MIN_INTERVAL: Duration = Duration::from_millis(200);
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_MAX: usize = 200;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_SUMMARY_CHARS: usize = 3_000;
const MAX_AUTHORS: usize = 30;
/// OpenAlex の 1 ページ目からの上限（page × per-page が 10,000 まで）
const MAX_START: u32 = 1_000;

type CacheKey = (String, u32, SearchSort);

#[derive(Default)]
pub struct OpenAlex {
    last_call: Mutex<Option<Instant>>,
    cache: Mutex<HashMap<CacheKey, (Instant, SearchResponse)>>,
}

pub type SharedOpenAlex = Arc<OpenAlex>;

/// OpenAlex 用の HTTP クライアント（リダイレクトは追わない）。
pub fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("paper-reader/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

impl OpenAlex {
    pub async fn search(
        &self,
        client: &reqwest::Client,
        input: &str,
        start: u32,
        sort: SearchSort,
    ) -> AppResult<SearchResponse> {
        let start = start.min(MAX_START);
        let key = (input.to_string(), start, sort);
        if let Some((at, resp)) = self.cache.lock().await.get(&key)
            && at.elapsed() < CACHE_TTL
        {
            return Ok(resp.clone());
        }
        let url = api_url(input, start, sort).map_err(|e| AppError::Internal(e.into()))?;
        let body = {
            let mut last = self.last_call.lock().await;
            if let Some(prev) = *last {
                let wait = MIN_INTERVAL.saturating_sub(prev.elapsed());
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
            }
            let r = fetch(client, url).await;
            *last = Some(Instant::now());
            r?
        };
        let resp = tokio::task::spawn_blocking(move || parse_works(&body, start))
            .await
            .map_err(|e| AppError::Internal(e.into()))?
            .ok_or_else(|| AppError::Upstream("OpenAlex の検索結果を解釈できません".into()))?;
        let mut cache = self.cache.lock().await;
        if cache.len() >= CACHE_MAX {
            cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
            if cache.len() >= CACHE_MAX {
                cache.clear();
            }
        }
        cache.insert(key, (Instant::now(), resp.clone()));
        Ok(resp)
    }
}

fn api_url(input: &str, start: u32, sort: SearchSort) -> Result<Url, url::ParseError> {
    let mut url = Url::parse(API_URL)?;
    let page = start / SEARCH_PAGE_SIZE + 1;
    url.query_pairs_mut()
        .append_pair("search", input)
        .append_pair("per-page", &SEARCH_PAGE_SIZE.to_string())
        .append_pair("page", &page.to_string())
        .append_pair(
            "sort",
            match sort {
                SearchSort::Relevance => "relevance_score:desc",
                SearchSort::Newest => "publication_date:desc",
            },
        )
        .append_pair(
            "select",
            "id,doi,display_name,publication_date,authorships,primary_location,locations,abstract_inverted_index,primary_topic",
        );
    Ok(url)
}

pub(crate) async fn fetch(client: &reqwest::Client, url: Url) -> AppResult<Vec<u8>> {
    fetch_from(client, url, "OpenAlex").await
}

/// 書誌のサイト `name` から JSON・XML を取る（宛先は呼ぶ側が固定する。リダイレクトは追わない）。
/// URL には鍵が入ることがあるので、エラーの文に出さない。
pub(crate) async fn fetch_from(
    client: &reqwest::Client,
    url: Url,
    name: &str,
) -> AppResult<Vec<u8>> {
    let mut resp = client.get(url).send().await.map_err(|e| {
        if e.is_timeout() {
            AppError::UpstreamTimeout(format!("{name} の検索がタイムアウトしました"))
        } else {
            AppError::Upstream(format!("{name} に接続できません: {}", e.without_url()))
        }
    })?;
    let status = resp.status().as_u16();
    if matches!(status, 403 | 429 | 503) {
        return Err(AppError::ServiceUnavailable(format!(
            "{name} の検索が混み合っているか、一時的に制限されています（HTTP {status}）。少し待ってからお試しください"
        )));
    }
    if !resp.status().is_success() {
        return Err(AppError::Upstream(format!(
            "{name} の検索に失敗しました（HTTP {status}）"
        )));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        AppError::Upstream(format!(
            "{name} の応答を受信できません: {}",
            e.without_url()
        ))
    })? {
        if buf.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(AppError::Upstream(format!("{name} の応答が大きすぎます")));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// `/works` の応答を検索結果にする。
pub fn parse_works(body: &[u8], start: u32) -> Option<SearchResponse> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let total = v
        .pointer("/meta/count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let items = v
        .get("results")?
        .as_array()?
        .iter()
        .filter_map(parse_work)
        .collect();
    Some(SearchResponse {
        total,
        start,
        items,
    })
}

pub(crate) fn parse_work(w: &Value) -> Option<SearchItem> {
    let title = normalize_whitespace(w.get("display_name").and_then(Value::as_str)?);
    if title.is_empty() {
        return None;
    }
    let authors = w
        .get("authorships")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.pointer("/author/display_name").and_then(Value::as_str))
                .map(normalize_whitespace)
                .filter(|s| !s.is_empty())
                .take(MAX_AUTHORS)
                .collect()
        })
        .unwrap_or_default();
    let summary: String = w
        .get("abstract_inverted_index")
        .map(rebuild_abstract)
        .unwrap_or_default()
        .chars()
        .take(MAX_SUMMARY_CHARS)
        .collect();
    let published = w
        .get("publication_date")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(10)
        .collect();
    let primary_category = w
        .pointer("/primary_topic/display_name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let urls = work_urls(w);
    let doi = w.get("doi").and_then(Value::as_str).unwrap_or_default();
    let id = openable_id(&urls, doi).unwrap_or_default();
    let venue = if id.is_empty() {
        w.pointer("/primary_location/source/display_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    } else {
        paper_reader_shared::paper_source_name(&id).to_string()
    };
    let link = if !id.is_empty() {
        paper_reader_shared::paper_open_url(&id)
    } else if doi.starts_with("https://doi.org/") {
        doi.to_string()
    } else {
        w.pointer("/primary_location/landing_page_url")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .unwrap_or_default()
            .to_string()
    };
    Some(SearchItem {
        id,
        title,
        authors,
        summary,
        published,
        primary_category,
        venue,
        link,
        doi: paper_reader_shared::biblio::clean_doi(doi).unwrap_or_default(),
        ..Default::default()
    })
}

/// 論文の置き場所の URL（主な置き場所・すべての置き場所の論文ページと PDF）。
fn work_urls(w: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |loc: &Value| {
        for key in ["landing_page_url", "pdf_url"] {
            if let Some(u) = loc.get(key).and_then(Value::as_str) {
                out.push(u.to_string());
            }
        }
    };
    if let Some(p) = w.get("primary_location") {
        push(p);
    }
    if let Some(locs) = w.get("locations").and_then(Value::as_array) {
        locs.iter().for_each(&mut push);
    }
    out
}

/// この画面で開ける論文の ID（arXiv は版なし）。開けなければ None。
pub fn openable_id(urls: &[String], doi: &str) -> Option<String> {
    let doi = doi
        .trim()
        .trim_start_matches("https://doi.org/")
        .to_ascii_lowercase();
    // arXiv: 置き場所の URL か、arXiv の DOI（10.48550/arxiv.<ID>）
    for u in urls {
        let Ok(url) = Url::parse(u) else { continue };
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        if host == "arxiv.org" || host == "www.arxiv.org" || host == "export.arxiv.org" {
            let path = url.path();
            let rest = path
                .strip_prefix("/abs/")
                .or_else(|| path.strip_prefix("/pdf/"))
                .map(|r| r.trim_end_matches(".pdf"));
            if let Some(id) = rest
                && is_arxiv_id(id)
            {
                return Some(crate::arxiv::base_id(id).to_string());
            }
        }
    }
    if let Some(id) = doi.strip_prefix("10.48550/arxiv.")
        && is_arxiv_id(id)
    {
        return Some(crate::arxiv::base_id(id).to_string());
    }
    // bioRxiv・medRxiv: DOI 10.1101/<suffix>。どちらかは置き場所の URL で見分ける
    if let Some(suffix) = doi.strip_prefix("10.1101/")
        && !suffix.is_empty()
        && suffix.len() <= 40
        && suffix.bytes().all(|c| c.is_ascii_digit() || c == b'.')
    {
        let prefix = urls.iter().find_map(|u| {
            let host = Url::parse(u).ok()?.host_str()?.to_ascii_lowercase();
            if host.ends_with("medrxiv.org") {
                Some(MEDRXIV_ID_PREFIX)
            } else if host.ends_with("biorxiv.org") {
                Some(BIORXIV_ID_PREFIX)
            } else {
                None
            }
        });
        if let Some(prefix) = prefix {
            return Some(format!("{prefix}{suffix}"));
        }
    }
    // ChemRxiv: 記事ページの URL
    for u in urls {
        let Ok(url) = Url::parse(u) else { continue };
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        if (host == "chemrxiv.org" || host == "www.chemrxiv.org")
            && let Some(id) = url.path().strip_prefix("/engage/chemrxiv/article-details/")
        {
            let id = id.trim_end_matches('/');
            if !id.is_empty() && id.len() <= 64 && id.bytes().all(|c| c.is_ascii_alphanumeric()) {
                return Some(format!("{CHEMRXIV_ID_PREFIX}{id}"));
            }
        }
    }
    None
}

/// OpenAlex の概要（語 → 位置の一覧）を文に戻す。
pub fn rebuild_abstract(index: &Value) -> String {
    let Some(map) = index.as_object() else {
        return String::new();
    };
    let mut words: Vec<(u64, &str)> = Vec::new();
    for (word, positions) in map {
        if let Some(ps) = positions.as_array() {
            for p in ps.iter().filter_map(Value::as_u64) {
                if p < 5_000 {
                    words.push((p, word.as_str()));
                }
            }
        }
    }
    words.sort_unstable_by_key(|(p, _)| *p);
    let joined: Vec<&str> = words.into_iter().map(|(_, w)| w).collect();
    normalize_whitespace(&joined.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn urls(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn maps_openable_ids() {
        assert_eq!(
            openable_id(&urls(&["https://arxiv.org/abs/1706.03762v5"]), ""),
            Some("1706.03762".into())
        );
        assert_eq!(
            openable_id(&urls(&["https://arxiv.org/pdf/2301.00001.pdf"]), ""),
            Some("2301.00001".into())
        );
        assert_eq!(
            openable_id(&[], "https://doi.org/10.48550/arXiv.2401.12345"),
            Some("2401.12345".into())
        );
        assert_eq!(
            openable_id(
                &urls(&["https://www.biorxiv.org/content/10.1101/2024.01.15.575123v1"]),
                "https://doi.org/10.1101/2024.01.15.575123"
            ),
            Some("biorxiv-2024.01.15.575123".into())
        );
        assert_eq!(
            openable_id(
                &urls(&["https://www.medrxiv.org/content/x"]),
                "https://doi.org/10.1101/2024.01.15.24301234"
            ),
            Some("medrxiv-2024.01.15.24301234".into())
        );
        assert_eq!(
            openable_id(
                &urls(&[
                    "https://chemrxiv.org/engage/chemrxiv/article-details/65a1b2c3d4e5f6a7b8c9d0e1"
                ]),
                ""
            ),
            Some("chemrxiv-65a1b2c3d4e5f6a7b8c9d0e1".into())
        );
        // 学術誌・不正な形は開けない
        assert_eq!(
            openable_id(
                &urls(&["https://ieeexplore.ieee.org/document/1"]),
                "https://doi.org/10.1109/x"
            ),
            None
        );
        assert_eq!(
            openable_id(&urls(&["https://arxiv.org/abs/../etc"]), ""),
            None
        );
        // 10.1101 でも置き場所が分からなければ開けない
        assert_eq!(
            openable_id(&[], "https://doi.org/10.1101/2024.01.15.1"),
            None
        );
        for id in [
            "1706.03762",
            "biorxiv-2024.01.15.575123",
            "chemrxiv-65a1b2c3d4e5f6a7b8c9d0e1",
        ] {
            assert!(paper_reader_shared::is_openable_paper_id(id), "{id}");
        }
    }

    #[test]
    fn rebuilds_abstracts() {
        let v = json!({ "We": [0], "robots.": [3], "study": [1], "legged": [2] });
        assert_eq!(rebuild_abstract(&v), "We study legged robots.");
        assert_eq!(rebuild_abstract(&json!(null)), "");
    }

    #[test]
    fn parses_works() {
        let body = json!({
            "meta": { "count": 2 },
            "results": [
                {
                    "display_name": "Legged  robots",
                    "doi": "https://doi.org/10.48550/arxiv.2401.12345",
                    "publication_date": "2024-01-22",
                    "authorships": [{ "author": { "display_name": "A. B" } }],
                    "primary_location": { "landing_page_url": "https://arxiv.org/abs/2401.12345", "source": { "display_name": "arXiv" } },
                    "abstract_inverted_index": { "Hi": [0] },
                    "primary_topic": { "display_name": "Robotics" }
                },
                {
                    "display_name": "Journal paper",
                    "doi": "https://doi.org/10.1109/x",
                    "primary_location": { "landing_page_url": "https://ieeexplore.ieee.org/document/1", "source": { "display_name": "IEEE T-RO" } }
                },
                { "display_name": null }
            ]
        });
        let r = parse_works(body.to_string().as_bytes(), 0).unwrap();
        assert_eq!(r.total, 2);
        assert_eq!(r.items.len(), 2);
        assert_eq!(r.items[0].id, "2401.12345");
        assert_eq!(r.items[0].title, "Legged robots");
        assert_eq!(r.items[0].venue, "arXiv");
        assert_eq!(r.items[0].link, "https://arxiv.org/abs/2401.12345");
        assert_eq!(r.items[0].summary, "Hi");
        assert_eq!(r.items[1].id, "");
        assert_eq!(r.items[1].venue, "IEEE T-RO");
        assert_eq!(r.items[1].link, "https://doi.org/10.1109/x");
    }

    #[test]
    fn builds_fixed_url() {
        let u = api_url("a&b=c", 40, SearchSort::Newest).unwrap();
        assert_eq!(u.host_str(), Some("api.openalex.org"));
        assert_eq!(u.path(), "/works");
        let q: HashMap<_, _> = u.query_pairs().into_owned().collect();
        assert_eq!(q["search"], "a&b=c");
        assert_eq!(q["page"], "3");
        assert_eq!(q["sort"], "publication_date:desc");
    }
}
