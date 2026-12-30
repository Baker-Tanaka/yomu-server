mod agent;
mod agent_copilot;
mod agent_local;
mod agent_tools;
mod ai_import;
mod app_settings;
mod arxiv;
mod ask;
mod assist;
mod audit;
mod auth;
mod backup;
mod biblio;
mod bookmark;
mod cache;
mod chat;
mod citations;
mod clock;
mod config;
mod dashboard;
mod db;
mod dict;
mod discussions;
mod doi;
mod error;
mod explain;
mod feedback;
mod glossary;
mod grammar;
mod grammar_api;
mod group_links;
pub(crate) mod groups;
mod history;
mod issues;
mod ja_search;
mod knowledge;
mod layout_translate;
mod library;
mod lineage;
mod llm;
mod my_library;
mod notes;
mod openalex;
mod paper;
mod paper_card;
mod papers;
mod passages;
mod pdfs;
mod preprints;
mod prompts;
mod ranking;
mod read_later;
mod request_guard;
mod research;
mod runs;
mod sanitize;
mod search;
mod secrecy;
mod settings;
mod shares;
mod sheaf_chat;
mod sheaf_content;
mod sheaf_draft;
mod sheaves;
mod static_files;
mod stored_issues;
mod tagger;
#[cfg(test)]
mod test_db;
mod translation;
mod trees;
mod watches;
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
    /// GitHub・GitLab の API 用（リダイレクトは追わない）
    pub issue_http: reqwest::Client,
    pub issues: Arc<issues::IssueState>,
    /// まだ DB に書いていないアクセス数（#83）
    pub access: Arc<dashboard::AccessCounter>,
    /// ログインに続けて失敗した利用者名
    pub login_guard: Arc<auth::LoginGuard>,
    /// サーバーの中で動いている AI の作業（#127）
    pub running: Arc<runs::Running>,
    /// 組版を保った PDF の翻訳（同時に 1 つ）
    pub layout_jobs: Arc<layout_translate::Jobs>,
    /// バックアップの最後の実行（#103。このサーバーが動き始めてから）
    pub backup_last: Arc<std::sync::Mutex<Option<paper_reader_shared::backup::LastRun>>>,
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
        issue_http: issues::client()?,
        issues: Arc::default(),
        access: Arc::default(),
        login_guard: Arc::default(),
        running: Arc::default(),
        backup_last: Arc::default(),
        layout_jobs: Arc::default(),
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
    for warning in config.legacy_warnings() {
        tracing::warn!("{warning}");
    }

    dashboard::spawn_flusher(state.clone());
    backup::spawn_scheduler(state.clone());
    audit::spawn_pruner(state.clone());
    if let Err(e) = runs::close_orphans(&state.db, clock::now_ms()).await {
        tracing::warn!(error = %e, "failed to close unfinished agent runs");
    }
    let pool = state.db.clone();
    tokio::spawn(async move {
        if let Err(e) = sheaf_draft::recheck_all(&pool).await {
            tracing::warn!(error = %e, "failed to check the quotes again");
        }
    });
    watches::spawn_scheduler(state.clone());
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
        .route("/papers/delete", post(papers::post_delete))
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
            "/my-library",
            get(my_library::get_list)
                .put(my_library::put)
                .delete(my_library::delete),
        )
        .route("/my-library/delete", post(my_library::post_delete))
        .route("/tags", put(my_library::put_tags))
        .route("/notes", get(notes::get_notes).put(notes::put_note))
        .route(
            "/import",
            post(ai_import::post_import).layer(axum::extract::DefaultBodyLimit::max(
                ai_import::MAX_IMPORT_BODY,
            )),
        )
        .route("/dashboard", get(dashboard::get_dashboard))
        .route("/audit", get(audit::get_audit).put(audit::put_settings))
        .route("/audit/csv", get(audit::get_csv))
        .route(
            "/secrecy",
            get(secrecy::get_secrecy).put(secrecy::put_secrecy),
        )
        .route(
            "/glossary",
            get(glossary::get_glossary).post(glossary::post_term),
        )
        .route("/glossary/import", post(glossary::post_import))
        .route("/glossary/{id}", delete(glossary::delete_term))
        .route(
            "/passages",
            get(passages::get_state)
                .put(passages::put_passages)
                .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route(
            "/card",
            get(paper_card::get_card).post(paper_card::post_card),
        )
        .route(
            "/groups/{id}/comments",
            get(discussions::get_comments).post(discussions::post_comment),
        )
        .route(
            "/groups/{id}/comments/{comment_id}",
            delete(discussions::delete_comment),
        )
        .route(
            "/groups/{id}/discussions",
            get(discussions::get_discussions),
        )
        .route(
            "/watches",
            get(watches::get_watches).post(watches::post_watch),
        )
        .route("/watches/seen", post(watches::post_seen))
        .route(
            "/watches/{id}",
            put(watches::put_watch).delete(watches::delete_watch),
        )
        .route("/watches/{id}/mute", put(watches::put_mute))
        .route("/watches/{id}/check", post(watches::post_check))
        .route("/layout-translate", get(layout_translate::get_status))
        .route(
            "/pdfs/{id}/layout-translate",
            post(layout_translate::post_start),
        )
        .route(
            "/jobs/llm/{token}/chat/completions",
            post(layout_translate::proxy),
        )
        .route(
            "/agent/settings",
            get(agent::get_settings).put(agent::put_settings),
        )
        .route("/agent/policy", put(agent::put_policy))
        .route("/agent/call", post(agent::post_call))
        .route("/agent/draft", post(agent::post_draft))
        .route("/agent/research", get(research::get_list))
        .route("/agent/research/{id}", delete(research::delete_one))
        .route("/agent/research/{id}/undo", post(research::post_undo))
        .route("/ask", get(ask::get_scope).post(ask::post_ask))
        .route(
            "/translation",
            get(translation::get_translation).post(translation::post_translate),
        )
        .route("/translation/block", post(translation::post_block))
        .route(
            "/figure",
            post(assist::post_figure).layer(axum::extract::DefaultBodyLimit::max(
                assist::MAX_FIGURE_BODY,
            )),
        )
        .route("/claim", post(assist::post_claim))
        .route("/biblio", get(biblio::get_biblio).put(biblio::put_biblio))
        .route("/export/references", get(biblio::get_export))
        .route("/import/references", post(biblio::post_import))
        .route("/doi", get(doi::get_doi))
        .route("/doi/import", post(doi::post_import))
        .route("/share-policy", put(secrecy::put_everyone))
        .route("/groups/{id}/policy", put(secrecy::put_group))
        .route("/backup", get(backup::get_backup).put(backup::put_backup))
        .route("/backup/run", post(backup::post_run))
        .route("/groups", get(groups::get_groups).post(groups::post_group))
        .route(
            "/groups/{id}",
            post(groups::post_group_rename).delete(groups::delete_group_handler),
        )
        .route(
            "/groups/{id}/members",
            put(groups::put_member).delete(groups::delete_member),
        )
        .route(
            "/groups/{id}/links",
            get(group_links::get_links).post(group_links::post_link),
        )
        .route(
            "/groups/{id}/links/{link_id}",
            delete(group_links::delete_link_handler),
        )
        .route("/members", get(groups::get_candidates))
        .route(
            "/lineage",
            get(lineage::get_list).post(lineage::post_create),
        )
        .route("/lineage/generate", post(lineage::post_generate))
        .route(
            "/lineage/{id}",
            get(lineage::get_one)
                .post(lineage::post_update)
                .delete(lineage::delete_handler),
        )
        .route("/tags/note", put(my_library::put_note))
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
        .route(
            "/library/trees",
            get(trees::get_trees).post(trees::post_tree),
        )
        .route(
            "/library/trees/{id}",
            post(trees::post_tree_update).delete(trees::delete_tree_handler),
        )
        .route(
            "/sheaves",
            get(sheaves::get_list).post(sheaves::post_create),
        )
        .route(
            "/sheaves/{id}",
            get(sheaf_content::get_detail)
                .post(sheaves::post_update)
                .delete(sheaves::delete_handler),
        )
        .route("/sheaves/{id}/body", put(sheaf_content::put_body))
        .route(
            "/sheaves/{id}/chat",
            get(sheaf_chat::get_chat)
                .post(sheaf_chat::post_chat)
                .delete(sheaf_chat::delete_chat),
        )
        .route(
            "/sheaves/{id}/runs",
            get(runs::get_runs).post(agent_local::post_run),
        )
        .route("/agent/seen", get(runs::get_seen))
        .route(
            "/agent/copilot",
            get(agent_copilot::get_account)
                .put(agent_copilot::put_account)
                .delete(agent_copilot::delete_account),
        )
        .route("/sheaves/{id}/runs/{run}/stop", post(runs::post_stop))
        .route("/paper/body", get(paper::get_body))
        .route("/sheaves/{id}/draft", delete(sheaf_draft::delete_draft))
        .route("/sheaves/{id}/draft/apply", post(sheaf_draft::post_apply))
        .route("/sheaves/{id}/draft/revise", post(sheaf_draft::post_revise))
        .route(
            "/sheaves/{id}/draft/restore",
            post(sheaf_draft::post_restore),
        )
        .route("/library/move", post(trees::post_move))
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
        .route("/pdfs/{id}/open", post(pdfs::post_open))
        .route("/pdfs/shared/{key}", post(pdfs::post_import_shared))
        .merge(optional_routes(config))
        .route("/auth/me", get(auth::get_me))
        // ログインせずに届くので、受け取る本文を小さくする
        .route(
            "/auth/login",
            post(auth::post_login).layer(axum::extract::DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/auth/logout", post(auth::post_logout))
        .route(
            "/auth/setup",
            post(auth::post_setup).layer(axum::extract::DefaultBodyLimit::max(8 * 1024)),
        )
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

    Router::new()
        .nest("/api", api)
        .fallback_service(static_files::service(&config.static_dir))
        .layer(axum::middleware::from_fn(static_files::cache_headers))
        // SSE（text/event-stream）は圧縮しない（tower-http の既定）。.br / .gz があるファイルはそのまま返す
        .layer(CompressionLayer::new())
        .nest("/webllm", webllm)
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
            .route("/issues", get(issues::get_issues))
            .route("/issues/import", post(stored_issues::post_import))
            .route(
                "/stored-issues",
                get(stored_issues::get_list).delete(stored_issues::delete_one),
            )
            .route(
                "/issue-tracker",
                get(issues::get_tracker).put(issues::put_tracker),
            )
            .route(
                "/issue-accounts",
                get(issues::get_accounts)
                    .put(issues::put_account)
                    .delete(issues::delete_account),
            );
    }
    r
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
        feedback: state.config.feedback_enabled,
        openalex: state.config.openalex_search,
        jstage: state.config.jstage_search,
        cinii: state.config.cinii_appid.is_some(),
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
}
