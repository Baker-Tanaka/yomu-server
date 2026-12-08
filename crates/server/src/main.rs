mod arxiv;
mod auth;
mod bookmark;
mod cache;
mod chat;
mod citations;
mod config;
mod db;
mod dev;
mod dict;
mod error;
mod explain;
mod feedback;
mod grammar;
mod grammar_api;
mod history;
mod knowledge;
mod library;
mod llm;
mod openalex;
mod paper;
mod papers;
mod pdfs;
mod preprints;
mod prompts;
mod ranking;
mod read_later;
mod request_guard;
mod sanitize;
mod search;
mod settings;
mod shares;
mod static_files;
mod tagger;
mod web_search;
mod words;

use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::extract::State;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use paper_reader_shared::HealthResponse;
use sqlx::SqlitePool;
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::error::AppError;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: SqlitePool,
    /// arXiv 取得用（リダイレクト検証つき）
    pub http: reqwest::Client,
    /// LLM ランタイムの疎通確認用（短いタイムアウト）
    pub llm_http: reqwest::Client,
    /// LLM の解説ストリーム用（全体のタイムアウトは無く、無通信が続いたら打ち切る）
    pub llm_stream_http: reqwest::Client,
    /// LLM への同時リクエストを 1 件に制限する
    pub llm_gate: Arc<tokio::sync::Semaphore>,
    /// 解説のプロンプトを最後に LLM へ読み込ませた時刻（UNIX 秒。explain::warm_up）
    pub warmed_at: Arc<std::sync::atomic::AtomicI64>,
    /// arXiv API（検索）用（宛先は export.arxiv.org に固定）
    pub search_http: reqwest::Client,
    pub searcher: search::SharedSearcher,
    /// OpenAlex（全分野の検索）用（宛先は api.openalex.org に固定、リダイレクトは追わない）
    pub openalex_http: reqwest::Client,
    pub openalex: openalex::SharedOpenAlex,
    /// 文法タグ（/api/admin/reload-grammar で差し替える）
    grammar: Arc<RwLock<Arc<grammar::GrammarData>>>,
    /// LLM ランタイムが response_format: json_schema を使えるか
    pub structured_output: Arc<AtomicBool>,
    pub feedback: Arc<feedback::FeedbackState>,
    /// 知識（RAG）の索引
    pub knowledge: knowledge::SharedIndex,
    /// チャットの Web 検索用（宛先は ollama.com に固定）
    pub web_search_http: reqwest::Client,
    /// アプリから Claude Code で Issue を実装する（実行中・最後の実行）
    pub dev: Arc<dev::DevState>,
    /// ログインに続けて失敗した利用者名
    pub login_guard: Arc<auth::LoginGuard>,
}

impl AppState {
    pub fn grammar(&self) -> Arc<grammar::GrammarData> {
        match self.grammar.read() {
            Ok(g) => g.clone(),
            // 書き込み中に panic したことは無いはずだが、その場合も読めるものを使う
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn set_grammar(&self, g: Arc<grammar::GrammarData>) {
        match self.grammar.write() {
            Ok(mut cur) => *cur = g,
            Err(poisoned) => *poisoned.into_inner() = g,
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // .env が無くてもよい。PAPER_READER_NO_DOTENV があれば読まない（security/target.sh のテスト用サーバー。
    // dotenvy は親のディレクトリもさかのぼって .env を探すので、作業ディレクトリを変えるだけでは本番の設定を読みうる）
    if std::env::var_os("PAPER_READER_NO_DOTENV").is_none() {
        let _ = dotenvy::dotenv();
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info,sqlx=warn")),
        )
        .init();

    let config = Config::from_env()?;
    tracing::info!(
        ?config,
        prompt_version = prompts::PROMPT_VERSION,
        "starting"
    );

    // 文法タグを読み込んで検証する（不正なら起動しない）
    let grammar_data = grammar::GrammarData::load(&config.grammar_tags_path)
        .context("文法タグの読み込みに失敗しました")?;
    tracing::info!(tags = grammar_data.tags.len(), "grammar loaded");

    let db = db::connect(&config.database_url).await?;
    let http = paper::build_client(config.allowed_hosts.clone())?;
    let search_http = paper::build_client(vec![search::API_HOST.to_string()])?;
    let llm_http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .build()?;
    let llm_stream_http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        // モデルの読み込みに時間がかかることがあるので長めにする
        .read_timeout(Duration::from_secs(120))
        .build()?;

    let state = AppState {
        config: Arc::new(config.clone()),
        db,
        http,
        llm_http,
        llm_stream_http,
        llm_gate: Arc::new(tokio::sync::Semaphore::new(1)),
        warmed_at: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        search_http,
        searcher: Arc::default(),
        openalex_http: openalex::client()?,
        openalex: Arc::default(),
        grammar: Arc::new(RwLock::new(Arc::new(grammar_data))),
        structured_output: Arc::new(AtomicBool::new(true)),
        web_search_http: web_search::client()?,
        dev: Arc::new(dev::DevState::default()),
        login_guard: Arc::default(),
        feedback: Arc::default(),
        knowledge: Arc::default(),
    };
    if !config.embed_model.is_empty() {
        knowledge::load(&state)
            .await
            .context("知識（RAG）の読み込みに失敗しました")?;
    }
    if !config.feedback_enabled {
        tracing::info!(
            "FEEDBACK_ENABLED が true でないため、不具合・要望（フィードバック）は使えません（既定は無効）"
        );
    }
    if let Some(warning) =
        dev_runner_warning(config.dev_runner_enabled, config.dev_runner_token.is_some())
    {
        tracing::warn!("{warning}");
    }

    if config.dev_runner_enabled {
        // 利用枠の回復を待っていた実行があれば、再開の予定を立て直す
        dev::restore(&state);
    }

    let app = router(state, &config);
    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("{} に bind できません", config.bind_addr))?;
    tracing::info!(
        "paper-reader {} listening on http://{}",
        paper_reader_shared::build_version_label(),
        config.bind_addr
    );
    // /api/admin/* で接続元を確認するため、接続情報を付ける
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

fn router(state: AppState, config: &Config) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .route("/paper", get(paper::get_paper))
        .route(
            "/papers",
            get(papers::get_papers).delete(papers::delete_paper),
        )
        .route("/paper-asset", get(papers::get_asset))
        .route(
            "/bookmark",
            put(bookmark::put_bookmark).delete(bookmark::delete_bookmark),
        )
        .route(
            "/read-later",
            get(read_later::get_list)
                .put(read_later::put_item)
                .delete(read_later::delete_item),
        )
        .route(
            "/shares",
            get(shares::get_shares)
                .put(shares::put_share)
                .delete(shares::delete_share),
        )
        .route(
            "/settings",
            get(settings::get_settings).put(settings::put_settings),
        )
        .route(
            "/library",
            get(library::get_library)
                .put(library::put_node)
                .delete(library::delete_node),
        )
        .route("/library/citations", get(citations::get_citations))
        .route("/library/queries", post(library::post_queries))
        .route("/library/auto-search", post(library::post_auto_search))
        .route("/library/investigate", post(library::post_investigate))
        .route("/dict", get(dict::get_dict))
        .route("/dict/ai", post(words::post_dict_ai))
        .route("/words", get(words::get_words).post(words::post_word))
        .route("/words/delete", post(words::post_delete))
        .route("/words/prune", post(words::post_prune))
        .route("/ranking", get(ranking::get_ranking))
        .route("/ranking/reset", post(ranking::post_reset))
        .route("/search", get(search::get_search))
        .route("/explain", post(explain::post_explain))
        .route("/chat", post(chat::post_chat))
        .route(
            "/knowledge",
            get(knowledge::get_knowledge)
                .post(knowledge::post_knowledge)
                .delete(knowledge::delete_knowledge),
        )
        .route(
            "/history",
            get(history::get_history).post(history::post_history),
        )
        .route("/history/{id}", delete(history::delete_history))
        .route("/grammar-tags", get(grammar_api::get_grammar_tags))
        .route("/admin/reload-grammar", post(grammar_api::post_reload))
        .route(
            "/pdfs",
            get(pdfs::get_list).post(pdfs::post_upload).layer(
                // PDF の中身をそのまま受け取るので、本文の上限を PDF_MAX_MB に合わせる（少し余裕を持たせ、上限超えは pdfs で 400 にする）
                axum::extract::DefaultBodyLimit::max(config.pdf_max_bytes as usize + 1024),
            ),
        )
        .route(
            "/pdfs/{id}",
            post(pdfs::post_rename).delete(pdfs::delete_pdf),
        )
        .route("/pdfs/{id}/file", get(pdfs::get_file))
        .route("/pdfs/shared/{key}", post(pdfs::post_import_shared))
        .merge(optional_routes(config))
        .route("/auth/me", get(auth::get_me))
        .route("/auth/login", post(auth::post_login))
        .route("/auth/logout", post(auth::post_logout))
        .route("/auth/setup", post(auth::post_setup))
        .route("/auth/password", post(auth::post_password))
        .route("/users", get(auth::get_users).post(auth::post_user))
        .route(
            "/users/{id}",
            post(auth::post_update_user).delete(auth::delete_user),
        )
        .fallback(|| async { AppError::NotFound("API が見つかりません".into()) })
        // ログインを確かめ、利用者をハンドラへ渡す（ログインせずに使える API は auth::is_public）
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::require_login,
        ));

    // 実験モード（端末の LLM）の WebLLM とモデル。重みは圧縮しても小さくならず大きいので、
    // CompressionLayer の外に置く（layer より後に足したルートには layer がかからない）
    let webllm = Router::new()
        .fallback_service(tower_http::services::ServeDir::new(&config.webllm_dir))
        .layer(axum::middleware::from_fn(static_files::webllm_headers));
    // PDF の表示に使う PDF.js（scripts/fetch_pdfjs.py が置く）。PDF を開いたときだけ読み込む
    let pdfjs = Router::new()
        .fallback_service(tower_http::services::ServeDir::new(&config.pdfjs_dir))
        .layer(axum::middleware::from_fn(static_files::webllm_headers));

    Router::new()
        .nest("/api", api)
        .fallback_service(static_files::service(&config.static_dir))
        .layer(axum::middleware::from_fn(static_files::cache_headers))
        // SSE（text/event-stream）は圧縮しない（tower-http の既定）。.br / .gz があるファイルはそのまま返す
        .layer(CompressionLayer::new())
        .nest("/webllm", webllm)
        .nest("/pdfjs", pdfjs)
        // Host・送信元の確認と、防御用のヘッダー（ハンドラが付けていないときだけ。断った応答にも付ける）。すべての要求にかける
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            request_guard::check_request,
        ))
        .layer(axum::middleware::from_fn(request_guard::security_headers))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// 設定で切り替える機能のルート。無効ならルートを作らない（/api の fallback で 404 になる）。
fn optional_routes(config: &Config) -> Router<AppState> {
    let mut r = Router::new();
    if config.feedback_enabled {
        r = r
            .route(
                "/feedback",
                get(feedback::get_feedback).post(feedback::post_submit),
            )
            .route("/feedback/preview", post(feedback::post_preview))
            .route("/feedback/{id}", delete(feedback::delete_feedback))
            .route(
                "/feedback/{id}/screenshot",
                get(feedback::get_screenshot)
                    .put(feedback::put_screenshot)
                    .layer(
                        // 画像をそのまま受け取る（上限超えは feedback で 400 にする）
                        axum::extract::DefaultBodyLimit::max(
                            paper_reader_shared::MAX_FEEDBACK_SCREENSHOT_BYTES + 1024,
                        ),
                    ),
            );
    }
    if config.dev_runner_enabled {
        if config.feedback_enabled {
            r = r.route("/feedback/{id}/issue", post(feedback::post_issue));
        }
        r = r
            .route("/dev/state", get(dev::get_state))
            .route("/dev/issues", get(dev::get_issues))
            .route("/dev/limits", post(dev::post_limits))
            .route("/dev/run", post(dev::post_run))
            .route("/dev/stop", post(dev::post_stop))
            .route("/dev/resume", post(dev::post_resume))
            .route("/dev/reply", post(dev::post_reply));
    }
    r
}

/// 以前の設定（DEV_RUNNER_TOKEN を置けば有効）のままだと、Issue 自動実装が黙って無効になるので、起動時に知らせる。
fn dev_runner_warning(enabled: bool, token_set: bool) -> Option<&'static str> {
    (!enabled && token_set).then_some(
        "DEV_RUNNER_TOKEN が設定されていますが、DEV_RUNNER_ENABLED が true でないため Issue 自動実装（/api/dev/*）は無効です。\
         使うなら .env に DEV_RUNNER_ENABLED=true を足してください（トークンは tailnet の利用者・Mac 上以外の端末から使うときだけ要ります）",
    )
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let model = state.config.llm_model.clone();
    let url = format!("{}/models", state.config.llm_base_url.trim_end_matches('/'));
    let models: Option<Vec<String>> = match state.llm_http.get(&url).send().await {
        Ok(r) if r.status().is_success() => r
            .json::<serde_json::Value>()
            .await
            .ok()
            .map(|v| model_ids(&v)),
        _ => None,
    };
    Json(HealthResponse {
        server: true,
        llm: Some(models.is_some()),
        model_available: models.map(|ids| ids.iter().any(|id| model_matches(id, &model))),
        model,
        version: paper_reader_shared::APP_VERSION.to_string(),
        git_hash: paper_reader_shared::GIT_HASH.to_string(),
        git_date: paper_reader_shared::GIT_DATE.to_string(),
        web_search: state.config.ollama_api_key.is_some(),
        dev_runner: state.config.dev_runner_enabled,
        feedback: state.config.feedback_enabled,
        openalex: state.config.openalex_search,
    })
}

/// OpenAI 互換 /models の `data[].id` を取り出す。
fn model_ids(v: &serde_json::Value) -> Vec<String> {
    v.get("data")
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// "qwen3:8b" と "qwen3:8b" は一致。タグ省略時は ":latest" とみなす。
fn model_matches(id: &str, model: &str) -> bool {
    let norm = |s: &str| {
        if s.contains(':') {
            s.to_string()
        } else {
            format!("{s}:latest")
        }
    };
    !model.is_empty() && norm(id) == norm(model)
}

/// Ctrl-C（SIGINT）か、launchd が停止時に送る SIGTERM で終了する。
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "failed to listen for ctrl-c");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models() {
        let v = serde_json::json!({"object":"list","data":[{"id":"gemma4:e4b"},{"id":"qwen3"}]});
        let ids = model_ids(&v);
        assert_eq!(ids, vec!["gemma4:e4b", "qwen3"]);
        assert!(model_matches("gemma4:e4b", "gemma4:e4b"));
        assert!(model_matches("qwen3", "qwen3:latest"));
        assert!(!model_matches("gemma4:e4b", "gemma4:12b"));
        assert!(!model_matches("x", ""));
    }

    #[test]
    fn dev_runner_needs_explicit_opt_in() {
        assert!(dev_runner_warning(false, false).is_none());
        assert!(
            dev_runner_warning(false, true)
                .unwrap()
                .contains("DEV_RUNNER_ENABLED=true")
        );
        assert!(dev_runner_warning(true, true).is_none());
        assert!(dev_runner_warning(true, false).is_none());
    }
}
