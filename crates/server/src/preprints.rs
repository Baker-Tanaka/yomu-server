//! arXiv 以外の論文サイト（bioRxiv・medRxiv・ChemRxiv）からの取得。
//!
//! - bioRxiv・medRxiv: 全文の HTML（`.full`）を取り、取れれば arXiv と同じく論文ペインに出す（本文のキャッシュも共有）。
//!   取れなければ PDF（`.full.pdf`）を取り、利用者の PDF に保存して PDF 表示で開く。版が URL に無ければ api.biorxiv.org で最新の版を引く
//! - ChemRxiv: 本文は PDF だけなので、公開 API で PDF の URL を引いて取り、利用者の PDF に保存する
//! - 取得先・リダイレクト先は、arXiv と同じく ALLOWED_HOSTS の https に限る（API が返した PDF の URL も確かめる）
//! - サイトが自動アクセスを防ぐ仕組みで拒否したら、ブラウザで PDF を保存してアップロードするよう案内する
//! - 一度 PDF を保存した論文は、次からはサイトにアクセスせずに保存済みの PDF を開く

use axum::body::Bytes;
use paper_reader_shared::pdf::PdfItem;
use paper_reader_shared::{BIORXIV_ID_PREFIX, MEDRXIV_ID_PREFIX};
use serde_json::Value;
use url::Url;

use crate::AppState;
use crate::arxiv;
use crate::error::{AppError, AppResult};

/// HTML・API の応答の上限サイズ
const MAX_HTML_BYTES: usize = 30 * 1024 * 1024;
const MAX_API_BYTES: usize = 2 * 1024 * 1024;
/// DOI の 10.1101/ の後の長さの上限
const MAX_SUFFIX_CHARS: usize = 40;

/// 論文の取得元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// arXiv（または ALLOWED_HOSTS に足したその他のホスト）。中身は arXiv の論文 ID
    Arxiv(String),
    Rxiv(RxivRef),
    /// ChemRxiv の記事 ID（英数字 24 文字ほど）
    ChemRxiv(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxivServer {
    Biorxiv,
    Medrxiv,
}

impl RxivServer {
    fn name(self) -> &'static str {
        match self {
            Self::Biorxiv => "bioRxiv",
            Self::Medrxiv => "medRxiv",
        }
    }

    /// api.biorxiv.org の server の名前
    fn api_name(self) -> &'static str {
        match self {
            Self::Biorxiv => "biorxiv",
            Self::Medrxiv => "medrxiv",
        }
    }

    fn host(self) -> &'static str {
        match self {
            Self::Biorxiv => "www.biorxiv.org",
            Self::Medrxiv => "www.medrxiv.org",
        }
    }

    fn id_prefix(self) -> &'static str {
        match self {
            Self::Biorxiv => BIORXIV_ID_PREFIX,
            Self::Medrxiv => MEDRXIV_ID_PREFIX,
        }
    }
}

/// bioRxiv・medRxiv の論文（DOI 10.1101/<suffix> と版）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RxivRef {
    pub server: RxivServer,
    /// 例: `2024.01.15.575123`
    pub suffix: String,
    pub version: Option<u32>,
}

impl RxivRef {
    /// 論文 ID（例: `biorxiv-2024.01.15.575123v1`）。版が分からなければ版なし。
    pub fn id(&self) -> String {
        let mut id = format!("{}{}", self.server.id_prefix(), self.suffix);
        if let Some(v) = self.version {
            id.push_str(&format!("v{v}"));
        }
        id
    }

    /// 論文ページの URL（案内に出す）
    fn page_url(&self) -> String {
        format!(
            "https://{}/content/10.1101/{}{}",
            self.server.host(),
            self.suffix,
            self.version_part()
        )
    }

    fn version_part(&self) -> String {
        self.version.map(|v| format!("v{v}")).unwrap_or_default()
    }
}

/// 入力の URL を解析・検証し、取得元を返す。https・ALLOWED_HOSTS・ポートなし・ユーザー情報なしに限る。
pub fn parse_source(input: &str, allowed_hosts: &[String]) -> AppResult<Source> {
    let url = Url::parse(input.trim())
        .map_err(|_| AppError::BadRequest(arxiv::UrlError::Invalid.to_string()))?;
    arxiv::validate_url(&url, allowed_hosts).map_err(|e| AppError::BadRequest(e.to_string()))?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    let server = match host {
        "biorxiv.org" => Some(RxivServer::Biorxiv),
        "medrxiv.org" => Some(RxivServer::Medrxiv),
        _ => None,
    };
    if let Some(server) = server {
        let (suffix, version) = parse_rxiv_path(url.path()).ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} の論文の URL（/content/10.1101/...）から論文を読み取れません",
                server.name()
            ))
        })?;
        return Ok(Source::Rxiv(RxivRef {
            server,
            suffix,
            version,
        }));
    }
    if host == "chemrxiv.org" {
        return parse_chemrxiv_path(url.path())
            .map(Source::ChemRxiv)
            .ok_or_else(|| {
                AppError::BadRequest(
                    "ChemRxiv の論文の URL（/engage/chemrxiv/article-details/...）から論文を読み取れません"
                        .into(),
                )
            });
    }
    arxiv::extract_arxiv_id(&url)
        .map(Source::Arxiv)
        .ok_or_else(|| AppError::BadRequest(arxiv::UrlError::NoPaperId.to_string()))
}

/// `/content/10.1101/2024.01.15.575123v1.full.pdf` → (`2024.01.15.575123`, Some(1))。
/// 数字の区切りが続く間を DOI とし、`v<数字>` で版を読む（`.full` などの後ろは捨てる）。
pub fn parse_rxiv_path(path: &str) -> Option<(String, Option<u32>)> {
    let rest = path.strip_prefix("/content/10.1101/")?;
    let rest = rest.split('/').next()?;
    let mut parts = Vec::new();
    let mut version = None;
    for token in rest.split('.') {
        if !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()) {
            parts.push(token);
            continue;
        }
        if let Some((num, v)) = token.split_once('v')
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && !v.is_empty()
            && v.bytes().all(|b| b.is_ascii_digit())
        {
            parts.push(num);
            version = v.parse().ok();
        }
        break;
    }
    let suffix = parts.join(".");
    (!suffix.is_empty() && suffix.len() <= MAX_SUFFIX_CHARS).then_some((suffix, version))
}

/// `/engage/chemrxiv/article-details/<記事 ID>` → 記事 ID（英数字だけ、64 文字まで）。
pub fn parse_chemrxiv_path(path: &str) -> Option<String> {
    let id = path
        .strip_prefix("/engage/chemrxiv/article-details/")?
        .trim_end_matches('/');
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| id.to_string())
}

/// 取得の失敗。
#[derive(Debug)]
enum DlError {
    /// 自動アクセスを防ぐ仕組みに拒否された（HTTP 403 / 429 / 503、確認のページ）
    Blocked,
    NotFound,
    Other(String),
}

/// サイトの確認のページ（Cloudflare など）らしいか。
pub fn looks_like_challenge(body: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&body[..body.len().min(64 * 1024)]).to_ascii_lowercase();
    [
        "challenge-platform",
        "cf-chl-",
        "<title>just a moment",
        "cf-browser-verification",
        "captcha",
    ]
    .iter()
    .any(|m| head.contains(m))
}

/// URL を確かめてから取る（`max` バイトまで）。
async fn download(state: &AppState, url: &Url, max: usize) -> Result<(Url, Vec<u8>), DlError> {
    arxiv::validate_url(url, &state.config.allowed_hosts)
        .map_err(|e| DlError::Other(e.to_string()))?;
    let mut resp = state
        .http
        .get(url.clone())
        .send()
        .await
        .map_err(|e| DlError::Other(e.to_string()))?;
    let status = resp.status().as_u16();
    if matches!(status, 403 | 429 | 503) {
        return Err(DlError::Blocked);
    }
    if status == 404 || status == 410 {
        return Err(DlError::NotFound);
    }
    if !resp.status().is_success() {
        return Err(DlError::Other(format!("HTTP {status}")));
    }
    if resp.content_length().is_some_and(|n| n as usize > max) {
        return Err(DlError::Other("大きすぎます".into()));
    }
    let final_url = resp.url().clone();
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| DlError::Other(e.to_string()))?
    {
        if buf.len() + chunk.len() > max {
            return Err(DlError::Other("大きすぎます".into()));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((final_url, buf))
}

/// ブラウザで PDF を保存してアップロードするよう案内する。
fn upload_hint(site: &str, page: &str, why: &str) -> AppError {
    AppError::Upstream(format!(
        "{site} から本文を取得できませんでした（{why}）。ブラウザで {page} を開いて PDF を保存し、\
         論文ライブラリの「手元の論文」の「PDF」からアップロードすると、この画面で読めます"
    ))
}

fn why(e: &DlError) -> String {
    match e {
        DlError::Blocked => "サイトの自動アクセスを防ぐ仕組みで拒否されました".into(),
        DlError::NotFound => "見つかりませんでした".into(),
        DlError::Other(m) => format!("取得に失敗しました: {m}"),
    }
}

/// bioRxiv・medRxiv: 版が分からなければ api.biorxiv.org で最新の版と題名を引く（引けなければそのまま）。
pub async fn resolve_rxiv(state: &AppState, mut r: RxivRef) -> (RxivRef, Option<String>) {
    if r.version.is_some() {
        return (r, None);
    }
    let api = format!(
        "https://api.biorxiv.org/details/{}/10.1101/{}/na/json",
        r.server.api_name(),
        r.suffix
    );
    let Ok(url) = Url::parse(&api) else {
        return (r, None);
    };
    match download(state, &url, MAX_API_BYTES).await {
        Ok((_, body)) => {
            let latest = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| latest_version(&v));
            if let Some((version, title)) = latest {
                r.version = Some(version);
                return (r, Some(title));
            }
            (r, None)
        }
        Err(e) => {
            tracing::info!(error = ?e, "rxiv api lookup failed; using the unversioned URL");
            (r, None)
        }
    }
}

/// api.biorxiv.org の details の応答から、最新の版と題名。
pub fn latest_version(v: &Value) -> Option<(u32, String)> {
    v.get("collection")?
        .as_array()?
        .iter()
        .filter_map(|e| {
            let version = match e.get("version")? {
                Value::String(s) => s.trim().parse().ok()?,
                Value::Number(n) => u32::try_from(n.as_u64()?).ok()?,
                _ => return None,
            };
            let title = e.get("title").and_then(Value::as_str).unwrap_or_default();
            Some((version, paper_reader_shared::normalize_whitespace(title)))
        })
        .max_by_key(|(v, _)| *v)
}

/// 取得した結果。
pub enum Fetched {
    /// 全文の HTML（無害化はまだ。呼び出し側で arXiv と同じ処理をする）
    Html {
        final_url: Url,
        body: String,
    },
    Pdf(PdfItem),
}

/// bioRxiv・medRxiv の本文を取る。全文の HTML が取れなければ PDF を取って保存する。
pub async fn fetch_rxiv(
    state: &AppState,
    uid: i64,
    r: &RxivRef,
    title_hint: Option<&str>,
) -> AppResult<Fetched> {
    let id = r.id();
    let filename = format!("{id}.pdf");
    if let Some(item) = crate::pdfs::find_fetched(&state.db, uid, &filename).await? {
        return Ok(Fetched::Pdf(item));
    }
    let base = format!(
        "https://{}/content/10.1101/{}{}",
        r.server.host(),
        r.suffix,
        r.version_part()
    );
    let html_url = Url::parse(&format!("{base}.full")).map_err(|e| AppError::Internal(e.into()))?;
    let html_failure = match download(state, &html_url, MAX_HTML_BYTES).await {
        Ok((final_url, body)) if !looks_like_challenge(&body) => {
            let body = String::from_utf8_lossy(&body).into_owned();
            let probe_url = final_url.clone();
            let probe = body.clone();
            let has_fulltext = tokio::task::spawn_blocking(move || {
                crate::sanitize::extract_rxiv_article(&probe, &probe_url).is_some()
            })
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
            if has_fulltext {
                return Ok(Fetched::Html { final_url, body });
            }
            DlError::Other("全文の HTML がありません".into())
        }
        Ok(_) => DlError::Blocked,
        Err(e) => e,
    };
    tracing::info!(%id, reason = ?html_failure, "rxiv html unavailable; trying the PDF");

    let pdf_url =
        Url::parse(&format!("{base}.full.pdf")).map_err(|e| AppError::Internal(e.into()))?;
    let page = r.page_url();
    let site = r.server.name();
    match download(state, &pdf_url, state.config.pdf_max_bytes as usize).await {
        Ok((_, data)) if crate::pdfs::is_pdf(&data) => {
            let title = title_hint
                .map(crate::pdfs::clean_title)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("{site} {}", r.suffix));
            let item =
                crate::pdfs::store(state, uid, title, filename, Bytes::from(data), true).await?;
            tracing::info!(%id, pdf = item.id, "rxiv pdf stored");
            Ok(Fetched::Pdf(item))
        }
        Ok(_) => Err(upload_hint(site, &page, &why(&DlError::Blocked))),
        Err(DlError::NotFound) if matches!(html_failure, DlError::NotFound) => Err(
            AppError::NotFound(format!("{site} にこの論文が見つかりません（{page}）")),
        ),
        Err(e) => Err(upload_hint(site, &page, &why(&e))),
    }
}

/// arXiv の論文で、保存済みの PDF（HTML 版が無くて以前 PDF を取ったもの）。
pub async fn find_arxiv_pdf(state: &AppState, uid: i64, id: &str) -> AppResult<Option<PdfItem>> {
    Ok(crate::pdfs::find_fetched(&state.db, uid, &arxiv_pdf_filename(id)).await?)
}

/// arXiv の PDF のファイル名（旧形式の ID の `/` は `_` に）。
pub fn arxiv_pdf_filename(id: &str) -> String {
    format!("arxiv-{}.pdf", id.replace('/', "_"))
}

/// arXiv の abs ページの `citation_title` の meta から題名を取る。
pub fn arxiv_abs_title(html: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(html);
    let sel = scraper::Selector::parse(r#"meta[name="citation_title"]"#).ok()?;
    let title = doc.select(&sel).next()?.value().attr("content")?;
    let title = crate::pdfs::clean_title(&paper_reader_shared::normalize_whitespace(title));
    (!title.is_empty()).then_some(title)
}

/// arXiv の HTML 版が無い論文の PDF を取って利用者の PDF に保存する（題名は abs ページから引く）。
pub async fn fetch_arxiv_pdf(state: &AppState, uid: i64, id: &str) -> AppResult<PdfItem> {
    if let Some(item) = find_arxiv_pdf(state, uid, id).await? {
        return Ok(item);
    }
    let page = format!("https://arxiv.org/abs/{id}");
    let page_url = Url::parse(&page).map_err(|e| AppError::Internal(e.into()))?;
    let title = match download(state, &page_url, MAX_API_BYTES).await {
        Ok((_, body)) => arxiv_abs_title(&String::from_utf8_lossy(&body)),
        Err(DlError::NotFound) => {
            return Err(AppError::NotFound(format!(
                "arXiv にこの論文が見つかりません（{page}）"
            )));
        }
        Err(e) => {
            tracing::info!(%id, reason = ?e, "arxiv abs page unavailable");
            None
        }
    };
    let pdf_url = Url::parse(&format!("https://arxiv.org/pdf/{id}"))
        .map_err(|e| AppError::Internal(e.into()))?;
    match download(state, &pdf_url, state.config.pdf_max_bytes as usize).await {
        Ok((_, data)) if crate::pdfs::is_pdf(&data) => {
            let title = title.unwrap_or_else(|| format!("arXiv {id}"));
            let item = crate::pdfs::store(
                state,
                uid,
                title,
                arxiv_pdf_filename(id),
                Bytes::from(data),
                true,
            )
            .await?;
            tracing::info!(%id, pdf = item.id, "arxiv pdf stored");
            Ok(item)
        }
        Ok(_) => Err(upload_hint("arXiv", &page, &why(&DlError::Blocked))),
        Err(DlError::NotFound) => Err(AppError::NotFound(format!(
            "arXiv にこの論文の PDF が見つかりません（{page}）"
        ))),
        Err(e) => Err(upload_hint("arXiv", &page, &why(&e))),
    }
}

/// ChemRxiv の PDF を取って保存する（公開 API で PDF の URL と題名を引く）。
pub async fn fetch_chemrxiv(state: &AppState, uid: i64, item_id: &str) -> AppResult<PdfItem> {
    let filename = format!("chemrxiv-{item_id}.pdf");
    if let Some(item) = crate::pdfs::find_fetched(&state.db, uid, &filename).await? {
        return Ok(item);
    }
    let page = format!("https://chemrxiv.org/engage/chemrxiv/article-details/{item_id}");
    let api = Url::parse(&format!(
        "https://chemrxiv.org/engage/chemrxiv/public-api/v1/items/{item_id}"
    ))
    .map_err(|e| AppError::Internal(e.into()))?;
    let body = match download(state, &api, MAX_API_BYTES).await {
        Ok((_, body)) => body,
        Err(DlError::NotFound) => {
            return Err(AppError::NotFound(format!(
                "ChemRxiv にこの論文が見つかりません（{page}）"
            )));
        }
        Err(e) => return Err(upload_hint("ChemRxiv", &page, &why(&e))),
    };
    let meta: Value = serde_json::from_slice(&body)
        .map_err(|_| upload_hint("ChemRxiv", &page, "論文の情報を読み取れませんでした"))?;
    let (title, pdf) = chemrxiv_meta(&meta)
        .ok_or_else(|| upload_hint("ChemRxiv", &page, "PDF の場所が分かりませんでした"))?;
    let pdf_url =
        Url::parse(&pdf).map_err(|_| upload_hint("ChemRxiv", &page, "PDF の場所が不正です"))?;
    if let Err(e) = arxiv::validate_url(&pdf_url, &state.config.allowed_hosts) {
        return Err(upload_hint(
            "ChemRxiv",
            &page,
            &format!("PDF の置き場所が許可されていません: {e}"),
        ));
    }
    match download(state, &pdf_url, state.config.pdf_max_bytes as usize).await {
        Ok((_, data)) if crate::pdfs::is_pdf(&data) => {
            let title = Some(crate::pdfs::clean_title(&title))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("ChemRxiv {item_id}"));
            let item =
                crate::pdfs::store(state, uid, title, filename, Bytes::from(data), true).await?;
            tracing::info!(item_id, pdf = item.id, "chemrxiv pdf stored");
            Ok(item)
        }
        Ok(_) => Err(upload_hint("ChemRxiv", &page, &why(&DlError::Blocked))),
        Err(e) => Err(upload_hint("ChemRxiv", &page, &why(&e))),
    }
}

/// 無料で公開されている版の PDF を取ってきて、利用者の PDF に保存する（許可したサイトだけ。`download` が確かめる）。
pub async fn import_open_pdf(
    state: &AppState,
    uid: i64,
    pdf_url: &str,
    title: &str,
    doi: &str,
) -> AppResult<PdfItem> {
    let safe: String = doi
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let filename = format!("doi-{safe}.pdf");
    if let Some(item) = crate::pdfs::find_fetched(&state.db, uid, &filename).await? {
        return Ok(item);
    }
    let page = format!("https://doi.org/{doi}");
    let url = Url::parse(pdf_url)
        .map_err(|_| upload_hint("論文のサイト", &page, "PDF の場所が不正です"))?;
    match download(state, &url, state.config.pdf_max_bytes as usize).await {
        Ok((_, data)) if crate::pdfs::is_pdf(&data) => {
            crate::pdfs::store(
                state,
                uid,
                title.to_string(),
                filename,
                Bytes::from(data),
                true,
            )
            .await
        }
        Ok(_) => Err(upload_hint("論文のサイト", &page, &why(&DlError::Blocked))),
        Err(e) => Err(upload_hint("論文のサイト", &page, &why(&e))),
    }
}

/// ChemRxiv の公開 API の記事から、題名と PDF の URL。
pub fn chemrxiv_meta(v: &Value) -> Option<(String, String)> {
    let pdf = v
        .pointer("/asset/original/url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let title = v.get("title").and_then(Value::as_str).unwrap_or_default();
    Some((title.to_string(), pdf.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hosts() -> Vec<String> {
        [
            "arxiv.org",
            "www.arxiv.org",
            "biorxiv.org",
            "www.biorxiv.org",
            "www.medrxiv.org",
            "chemrxiv.org",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn parses_sources() {
        let h = hosts();
        assert_eq!(
            parse_source("https://arxiv.org/abs/1706.03762", &h).unwrap(),
            Source::Arxiv("1706.03762".into())
        );
        assert_eq!(
            parse_source(
                "https://www.biorxiv.org/content/10.1101/2024.01.15.575123v2.full",
                &h
            )
            .unwrap(),
            Source::Rxiv(RxivRef {
                server: RxivServer::Biorxiv,
                suffix: "2024.01.15.575123".into(),
                version: Some(2),
            })
        );
        assert_eq!(
            parse_source(
                "https://www.medrxiv.org/content/10.1101/2024.01.15.24301234",
                &h
            )
            .unwrap(),
            Source::Rxiv(RxivRef {
                server: RxivServer::Medrxiv,
                suffix: "2024.01.15.24301234".into(),
                version: None,
            })
        );
        assert_eq!(
            parse_source(
                "https://chemrxiv.org/engage/chemrxiv/article-details/65a1b2c3d4e5f6a7b8c9d0e1",
                &h
            )
            .unwrap(),
            Source::ChemRxiv("65a1b2c3d4e5f6a7b8c9d0e1".into())
        );
        // 許可していないホスト（medrxiv.org は www なしを許可していない）・http・別の形は拒否
        assert!(parse_source("https://medrxiv.org/content/10.1101/123456v1", &h).is_err());
        assert!(parse_source("http://www.biorxiv.org/content/10.1101/123456v1", &h).is_err());
        assert!(parse_source("https://www.biorxiv.org/collection/neuroscience", &h).is_err());
        assert!(
            parse_source(
                "https://chemrxiv.org/engage/chemrxiv/article-details/../x",
                &h
            )
            .is_err()
        );
        assert!(parse_source("https://ssrn.com/abstract=1", &h).is_err());
    }

    #[test]
    fn parses_rxiv_paths() {
        assert_eq!(
            parse_rxiv_path("/content/10.1101/2024.01.15.575123v1.full.pdf"),
            Some(("2024.01.15.575123".into(), Some(1)))
        );
        assert_eq!(
            parse_rxiv_path("/content/10.1101/2024.01.15.575123v3.full-text"),
            Some(("2024.01.15.575123".into(), Some(3)))
        );
        assert_eq!(
            parse_rxiv_path("/content/10.1101/123456"),
            Some(("123456".into(), None))
        );
        assert_eq!(
            parse_rxiv_path("/content/10.1101/2020.03.01.123456.abstract"),
            Some(("2020.03.01.123456".into(), None))
        );
        assert_eq!(parse_rxiv_path("/content/10.1101/"), None);
        assert_eq!(parse_rxiv_path("/content/10.1101/abc"), None);
        assert_eq!(parse_rxiv_path("/content/early/2024/01/17/x"), None);
        assert_eq!(
            parse_rxiv_path(&format!("/content/10.1101/{}", "1".repeat(41))),
            None
        );
    }

    #[test]
    fn rxiv_ids() {
        let r = RxivRef {
            server: RxivServer::Medrxiv,
            suffix: "2024.01.15.24301234".into(),
            version: Some(2),
        };
        assert_eq!(r.id(), "medrxiv-2024.01.15.24301234v2");
        assert!(crate::papers::is_valid_paper_id(&r.id()));
        assert_eq!(arxiv::base_id(&r.id()), "medrxiv-2024.01.15.24301234");
        assert_eq!(
            paper_reader_shared::paper_open_url(&r.id()),
            "https://www.medrxiv.org/content/10.1101/2024.01.15.24301234v2"
        );
    }

    #[test]
    fn arxiv_pdf_names_and_titles() {
        assert_eq!(arxiv_pdf_filename("1706.03762v5"), "arxiv-1706.03762v5.pdf");
        assert_eq!(
            arxiv_pdf_filename("hep-th/9901001"),
            "arxiv-hep-th_9901001.pdf"
        );
        let html = r#"<html><head><meta name="citation_title" content="Attention  Is All
            You Need"></head></html>"#;
        assert_eq!(
            arxiv_abs_title(html),
            Some("Attention Is All You Need".into())
        );
        assert_eq!(arxiv_abs_title("<html></html>"), None);
    }

    #[test]
    fn detects_challenge_pages() {
        assert!(looks_like_challenge(
            b"<html><head><title>Just a moment...</title>"
        ));
        assert!(looks_like_challenge(
            b"<script src=\"/cdn-cgi/challenge-platform/x\">"
        ));
        assert!(!looks_like_challenge(
            b"<html><div class=\"fulltext-view\"><p>x</p></div>"
        ));
    }

    #[test]
    fn reads_api_metadata() {
        let v = json!({ "collection": [
            { "version": "1", "title": "Old  title" },
            { "version": "3", "title": "New title" },
            { "version": "2", "title": "Mid" }
        ]});
        assert_eq!(latest_version(&v), Some((3, "New title".into())));
        assert_eq!(latest_version(&json!({ "collection": [] })), None);
        assert_eq!(latest_version(&json!({ "messages": [] })), None);

        let c = json!({ "title": "T", "asset": { "original": { "url": "https://chemrxiv.org/a.pdf" } } });
        assert_eq!(
            chemrxiv_meta(&c),
            Some(("T".into(), "https://chemrxiv.org/a.pdf".into()))
        );
        assert_eq!(chemrxiv_meta(&json!({ "title": "T" })), None);
    }
}
