//! `GET /api/paper?url=` — arXiv の HTML 版を取得し、本文を無害化して返す。

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use paper_reader_shared::{PaperQuery, PaperResponse};
use reqwest::StatusCode;
use url::Url;

use crate::AppState;
use crate::arxiv;
use crate::error::{AppError, AppResult};
use crate::{preprints, sanitize};

/// 取得する HTML の上限サイズ
const MAX_HTML_BYTES: usize = 30 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

/// arXiv 取得用の HTTP クライアント。リダイレクト先も https + 許可ホストに限定する。
pub fn build_client(allowed_hosts: Vec<String>) -> anyhow::Result<reqwest::Client> {
    let hosts = Arc::new(allowed_hosts);
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("リダイレクトが多すぎます");
        }
        match arxiv::validate_url(attempt.url(), &hosts) {
            Ok(()) => attempt.follow(),
            Err(e) => attempt.error(format!("許可されていないリダイレクト先です: {e}")),
        }
    });
    Ok(reqwest::Client::builder()
        .redirect(policy)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .user_agent(concat!("paper-reader/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

pub async fn get_paper(
    State(state): State<AppState>,
    user: crate::auth::CurrentUser,
    query: Result<Query<PaperQuery>, QueryRejection>,
) -> AppResult<Json<PaperResponse>> {
    let Query(q) =
        query.map_err(|_| AppError::BadRequest("url パラメータを指定してください".into()))?;
    let (id, rxiv) = match preprints::parse_source(&q.url, &state.config.allowed_hosts)? {
        preprints::Source::Arxiv(id) => (id, None),
        preprints::Source::ChemRxiv(item) => {
            // 本文は PDF だけ。取ってきて利用者の PDF に保存し、PDF 表示で開いてもらう
            let pdf = preprints::fetch_chemrxiv(&state, user.id, &item).await?;
            return Ok(Json(pdf_response(pdf, &q.url)));
        }
        preprints::Source::Rxiv(r) => {
            let (r, title) = preprints::resolve_rxiv(&state, r).await;
            (r.id(), Some((r, title)))
        }
    };

    let Some((r, title)) = rxiv else {
        return match load_arxiv_paper(&state, &id).await {
            Ok(paper) => Ok(Json(respond(&state, user.id, paper).await)),
            // HTML 版が無い論文（古い論文・HTML 版の生成に失敗したもの）は PDF で開く
            Err(AppError::NotFound(_)) => {
                let pdf = preprints::fetch_arxiv_pdf(&state, user.id, &id).await?;
                Ok(Json(pdf_response(pdf, &q.url)))
            }
            Err(e) => Err(e),
        };
    };
    if let Some(cached) = crate::db::get_paper(&state.db, &id).await? {
        tracing::debug!(%id, "paper cache hit");
        return Ok(Json(respond(&state, user.id, cached).await));
    }
    let (final_url, body) =
        match preprints::fetch_rxiv(&state, user.id, &r, title.as_deref()).await? {
            preprints::Fetched::Html { final_url, body } => (final_url, body),
            preprints::Fetched::Pdf(pdf) => return Ok(Json(pdf_response(pdf, &q.url))),
        };
    let paper = build_paper(id, final_url, body, true).await?;
    cache_paper(&state, &paper).await;
    Ok(Json(respond(&state, user.id, paper).await))
}

#[derive(Debug, serde::Deserialize)]
pub struct BodyQuery {
    pub id: String,
}

/// `GET /api/paper/body?id=` — 質問に使う本文だけを返す（Sheaf の論文を画面の裏で取り込むため）。
/// 見た論文としては記録しない。HTML の全文が無い論文は 404（PDF は、開いたときに画面が取り込む）。
pub async fn get_body(
    State(state): State<AppState>,
    _user: crate::auth::CurrentUser,
    query: Result<Query<BodyQuery>, QueryRejection>,
) -> AppResult<Json<PaperResponse>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("id を指定してください".into()))?;
    if let Some(cached) = crate::db::get_paper(&state.db, &q.id).await? {
        return readable(cached).map(Json);
    }
    if !paper_reader_shared::is_arxiv_id(&q.id) {
        return Err(AppError::NotFound(
            "この論文は、開くと質問に使えるようになります".into(),
        ));
    }
    Ok(Json(load_arxiv_paper(&state, &q.id).await?))
}

/// arXiv の論文の本文（無害化済み）。キャッシュにあればそれを、無ければ HTML 版を取ってきてキャッシュする。
/// 見た論文としては記録しない（引用グラフで参考文献を取り出すときにも使う）。
pub async fn load_arxiv_paper(state: &AppState, id: &str) -> AppResult<PaperResponse> {
    if let Some(cached) = crate::db::get_paper(&state.db, id).await? {
        tracing::debug!(%id, "paper cache hit");
        return readable(cached);
    }
    let source = arxiv::html_url(id);
    let source_url = Url::parse(&source).map_err(|e| AppError::Internal(e.into()))?;
    // html_url は固定ホストだが、設定の ALLOWED_HOSTS とも整合するか念のため確認する
    arxiv::validate_url(&source_url, &state.config.allowed_hosts)
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let (final_url, body) = fetch_html(&state.http, source_url).await?;
    let paper = build_paper(id.to_string(), final_url, body, false).await?;
    let paper = readable(paper)?;
    cache_paper(state, &paper).await;
    Ok(paper)
}

/// 文字の無い HTML は、HTML 版が無いのと同じに扱う（PDF で開く）。
fn readable(paper: PaperResponse) -> AppResult<PaperResponse> {
    if sanitize::has_readable_text(&paper.html) {
        return Ok(paper);
    }
    Err(AppError::NotFound(
        "この論文の HTML 版はページの画像だけで、文字がありません".into(),
    ))
}

async fn cache_paper(state: &AppState, paper: &PaperResponse) {
    if let Err(e) = crate::db::put_paper(&state.db, paper).await {
        // キャッシュの失敗は応答を妨げない
        tracing::warn!(error = %e, "failed to cache paper");
    }
}

/// 取ってきた HTML から本文を取り出して無害化する（重いので別スレッドで）。
async fn build_paper(
    id: String,
    final_url: Url,
    body: String,
    rxiv: bool,
) -> AppResult<PaperResponse> {
    tokio::task::spawn_blocking(move || -> AppResult<PaperResponse> {
        let extracted = if rxiv {
            sanitize::extract_rxiv_article(&body, &final_url)
        } else {
            sanitize::extract_article(&body, &final_url)
        };
        let extracted = extracted.ok_or_else(|| {
            AppError::NotFound(format!(
                "論文 {id} の HTML 版から本文を見つけられませんでした"
            ))
        })?;
        Ok(PaperResponse {
            title: if extracted.title.is_empty() {
                id.clone()
            } else {
                extracted.title
            },
            html: sanitize::sanitize(&extracted.body_html, &extracted.base_url),
            source_url: final_url.to_string(),
            id,
            bookmark: None,
            pdf: None,
        })
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))?
}

/// 本文を PDF で開いてもらう応答（PDF は利用者の PDF に保存済み）。
fn pdf_response(pdf: paper_reader_shared::pdf::PdfItem, page: &str) -> PaperResponse {
    PaperResponse {
        id: pdf.paper_id(),
        title: pdf.title.clone(),
        html: String::new(),
        source_url: page.to_string(),
        bookmark: None,
        pdf: Some(pdf),
    }
}

/// 見た論文として記録し、図をサーバー経由（キャッシュ）に書き換えて返す。
async fn respond(state: &AppState, uid: i64, mut paper: PaperResponse) -> PaperResponse {
    // 読み始める前に、解説のプロンプトを LLM に読み込ませておく（LLM が空いていれば）
    crate::explain::warm_up(state);
    if let Err(e) = crate::db::record_visit(&state.db, uid, &paper).await {
        tracing::warn!(error = %e, "failed to record paper visit");
    }
    let base = arxiv::base_id(&paper.id).to_string();
    if let Err(e) = crate::shares::record_viewer(&state.db, uid, "paper", &base).await {
        tracing::warn!(error = %e, "failed to record share viewer");
    }
    paper.html = crate::papers::proxy_images(&paper.html, &state.config.allowed_hosts);
    // 付箋も一緒に返す（開いてすぐ付箋の位置へ移れるように）
    paper.bookmark = match crate::db::get_bookmark(&state.db, uid, arxiv::base_id(&paper.id)).await
    {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "failed to load bookmark");
            None
        }
    };
    paper
}

async fn fetch_html(client: &reqwest::Client, url: Url) -> AppResult<(Url, String)> {
    let mut resp = client.get(url.clone()).send().await.map_err(map_reqwest)?;
    let status = resp.status();
    if status == StatusCode::NOT_FOUND {
        return Err(AppError::NotFound(
            "この論文には HTML 版がありません（arXiv で HTML 版が生成されていないか、論文 ID が存在しません）"
                .into(),
        ));
    }
    if !status.is_success() {
        return Err(AppError::Upstream(fetch_failed_message(status.as_u16())));
    }
    if resp
        .content_length()
        .is_some_and(|n| n as usize > MAX_HTML_BYTES)
    {
        return Err(AppError::Upstream("論文の HTML が大きすぎます".into()));
    }
    let final_url = resp.url().clone();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(map_reqwest)? {
        if buf.len() + chunk.len() > MAX_HTML_BYTES {
            return Err(AppError::Upstream("論文の HTML が大きすぎます".into()));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((final_url, String::from_utf8_lossy(&buf).into_owned()))
}

/// arXiv から本文を取れなかったときのメッセージ。拒否・制限（403 / 429 / 503）なら次にできることを添える。
fn fetch_failed_message(status: u16) -> String {
    match status {
        403 | 429 | 503 => format!(
            "arXiv に拒否されました（HTTP {status}）。短時間の連続アクセスや回線の制限で、arXiv が自動アクセスを一時的に止めている可能性があります。\
             しばらく待ってからもう一度開くか、arXiv の論文ページから PDF を保存して論文ライブラリの「手元の論文」の「PDF」からアップロードすると読めます。"
        ),
        _ => format!("arXiv から取得できませんでした（HTTP {status}）"),
    }
}

fn map_reqwest(e: reqwest::Error) -> AppError {
    if e.is_timeout() {
        AppError::UpstreamTimeout("arXiv への接続がタイムアウトしました".into())
    } else if e.is_redirect() {
        AppError::BadRequest(format!("リダイレクトを拒否しました: {e}"))
    } else {
        AppError::Upstream(format!("arXiv への接続に失敗しました: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::fetch_failed_message;

    #[test]
    fn blocked_fetch_suggests_pdf_upload() {
        for status in [403, 429, 503] {
            let msg = fetch_failed_message(status);
            assert!(msg.contains(&format!("HTTP {status}")), "{msg}");
            assert!(msg.contains("PDF"), "{msg}");
        }
        assert_eq!(
            fetch_failed_message(500),
            "arXiv から取得できませんでした（HTTP 500）"
        );
    }
}
