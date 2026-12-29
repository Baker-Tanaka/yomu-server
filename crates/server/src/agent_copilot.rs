//! GitHub Copilot に、Sheaf の調べものを任せる（#127）。
//!
//! - `COPILOT_BIN`（Copilot CLI）を設定したサーバーだけ。1 回の作業ごとに別のプロセスで動かし、終わったら消す
//! - 本人が登録したトークンで動かす（ほかの人のトークンも、サーバーのログインも使わない）。トークンは暗号化して置き、返さない
//! - 使えるのは Yomu の道具だけ（WebMCP と同じ 6 つと、arXiv の検索）。ファイル・コマンド・Web は使わせない
//! - 渡す範囲・社外秘の除外・任せた Sheaf だけという決まりは、WebMCP と同じ所（`agent.rs`）で確かめる
//! - 送る前に、利用者の承認が要る（`RunStart::consent`）

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use copilot_sdk::tool::ToolHandler;
use copilot_sdk::types::{CreateSessionOptions, MessageOptions, Tool, ToolInvocation, ToolResult};
use copilot_sdk::{Client, ClientMode};
use paper_reader_shared::agent::{AgentCall, UPDATE_SHEAF_TOOL};
use paper_reader_shared::agent_bridge::{ADD_PAPERS, draft_put, tools};
use paper_reader_shared::agent_run::{CopilotAccount, CopilotToken, RunEvent, RunStart};
use paper_reader_shared::sheaf_prompt::sheaf_prompt;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::auth::CurrentUser;
use crate::clock::{now_ms, now_secs};
use crate::config::Secret;
use crate::error::{AppError, AppResult, json_body};
use crate::issues::{TokenCipher, cipher};
use crate::runs::{self, COPILOT_AI};
use crate::{AppState, agent};

pub const SEARCH_TOOL: &str = "search_arxiv";
/// 1 回の作業の長さの上限
const LIMIT: Duration = Duration::from_secs(20 * 60);
/// 検索で返す論文の数と、概要の長さ
const FOUND: usize = 15;
const SUMMARY_CHARS: usize = 600;

// ───────────── 本人のトークン ─────────────

fn aad(user_id: i64) -> String {
    format!("paper-reader-copilot-token:{user_id}")
}

/// Copilot が受け付ける形のトークンか。
fn clean_token(token: &str) -> AppResult<String> {
    let t = token.trim();
    let known = ["github_pat_", "gho_", "ghu_"]
        .iter()
        .any(|p| t.starts_with(p));
    if known && t.len() <= 500 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Ok(t.to_string());
    }
    Err(AppError::BadRequest(
        "github_pat_ で始まるトークン（fine-grained personal access token）を入れてください。ghp_ で始まる古い形は、Copilot では使えません".into(),
    ))
}

async fn save_token(
    pool: &SqlitePool,
    cipher: &TokenCipher,
    user_id: i64,
    token: &str,
) -> AppResult<()> {
    let (nonce, sealed) = cipher.seal(token, &aad(user_id))?;
    sqlx::query(
        "INSERT INTO copilot_accounts (user_id, nonce, sealed, updated_at) VALUES (?, ?, ?, ?)
         ON CONFLICT(user_id) DO UPDATE SET nonce = excluded.nonce, sealed = excluded.sealed, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(nonce)
    .bind(sealed)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

async fn load_token(
    pool: &SqlitePool,
    cipher: &TokenCipher,
    user_id: i64,
) -> sqlx::Result<Option<Secret>> {
    let row: Option<(Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT nonce, sealed FROM copilot_accounts WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(n, s)| cipher.open(&n, &s, &aad(user_id))))
}

async fn account(state: &AppState, user_id: i64) -> AppResult<CopilotAccount> {
    let available = state.config.copilot_bin.is_some() && state.config.issue_token_key.is_some();
    let registered = available
        && load_token(&state.db, &cipher(state)?, user_id)
            .await?
            .is_some();
    Ok(CopilotAccount {
        available,
        registered,
    })
}

/// `GET /api/agent/copilot`
pub async fn get_account(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<CopilotAccount>> {
    Ok(Json(account(&state, user.id).await?))
}

/// `PUT /api/agent/copilot` — 自分のトークンを登録する。
pub async fn put_account(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<CopilotToken>, JsonRejection>,
) -> AppResult<Json<CopilotAccount>> {
    let token = clean_token(&json_body(body)?.token)?;
    save_token(&state.db, &cipher(&state)?, user.id, &token).await?;
    crate::audit::note("Copilot のトークンを登録");
    Ok(Json(account(&state, user.id).await?))
}

/// `DELETE /api/agent/copilot`
pub async fn delete_account(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<StatusCode> {
    sqlx::query("DELETE FROM copilot_accounts WHERE user_id = ?")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ───────────── 頼む ─────────────

/// 動かしてよいか（サーバーの設定・本人の登録・任せるスイッチ・承認）。
fn check_start(req: &RunStart, server: bool, account: bool, open: bool) -> AppResult<()> {
    let refuse = |m: &str| Err(AppError::BadRequest(m.into()));
    if !server {
        return refuse(
            "このサーバーでは Copilot を使えません（.env の COPILOT_BIN と ISSUE_TOKEN_KEY が要ります）",
        );
    }
    if !account {
        return refuse("先に「LLM 連携」で、自分の Copilot を登録してください");
    }
    if !open {
        return refuse("先に、この Sheaf の「外の AI にも任せる」をオンにしてください");
    }
    if !req.consent {
        return refuse("GitHub に送る内容の承認が要ります");
    }
    Ok(())
}

/// 引数の Sheaf と名前を、この作業のものに固定する（ほかの Sheaf に触れさせない）。
fn own_args(args: Value, sheaf: i64) -> Value {
    let mut args = if args.is_object() { args } else { json!({}) };
    args["sheaf_id"] = json!(sheaf);
    args["ai"] = json!(COPILOT_AI);
    args
}

/// 渡す道具（名前・説明・引数の形）。
fn definitions() -> Vec<(String, String, Value)> {
    let mut all: Vec<(String, String, Value)> = tools()
        .into_iter()
        .map(|t| (t.name.into(), t.description.into(), t.input_schema))
        .collect();
    all.push((
        SEARCH_TOOL.into(),
        "Search arXiv. Returns id, title, authors, date and abstract of up to 15 papers.".into(),
        json!({ "type": "object", "required": ["query"], "properties": {
            "query": { "type": "string", "description": "English keywords." },
            "newest": { "type": "boolean", "description": "True to sort by submission date instead of relevance." },
        } }),
    ));
    all
}

/// 1 回の作業のあいだ、道具の呼び出しに答える。
#[derive(Clone)]
struct Work {
    state: AppState,
    user: CurrentUser,
    sheaf: i64,
    run: i64,
}

impl Work {
    async fn call(&self, tool: &str, args: Value) -> AppResult<Value> {
        let args = own_args(args, self.sheaf);
        if tool == SEARCH_TOOL {
            return self.search(&args).await;
        }
        if matches!(tool, ADD_PAPERS | UPDATE_SHEAF_TOOL) {
            let put = draft_put(tool, &args).map_err(AppError::BadRequest)?;
            let finish = put.finish;
            let reply = agent::write_draft(&self.state, &self.user, put).await?;
            let mut out = json!(reply);
            if finish {
                out["next"] =
                    json!("The user will review the draft in Yomu. Stop here and end your turn.");
            }
            return Ok(out);
        }
        let call = AgentCall {
            tool: tool.to_string(),
            args,
            ai: COPILOT_AI.into(),
        };
        Ok(agent::call_tool(&self.state, &self.user, &call)
            .await?
            .result)
    }

    async fn search(&self, args: &Value) -> AppResult<Value> {
        // 一時停止・管理者の決まりは、検索でも守る
        agent::require(&self.state, self.user.id, "yomu_find_papers").await?;
        let query = args["query"].as_str().unwrap_or("").trim().to_string();
        runs::log(
            &self.state,
            self.run,
            RunEvent::Searching {
                query: query.clone(),
            },
        )
        .await;
        let (http, searcher) = (&self.state.search_http, &self.state.searcher);
        let found = if args["newest"] == true {
            searcher.newest(http, &query).await?
        } else {
            searcher.search_first_page(http, &query).await?
        };
        let papers: Vec<Value> = found
            .into_iter()
            .take(FOUND)
            .map(|p| {
                let summary: String = p.summary.chars().take(SUMMARY_CHARS).collect();
                json!({ "id": p.id, "title": p.title, "authors": p.authors, "published": p.published, "abstract": summary })
            })
            .collect();
        Ok(json!({ "papers": papers }))
    }
}

struct Handler {
    name: String,
    work: Work,
}

#[async_trait::async_trait]
impl ToolHandler for Handler {
    async fn call(&self, inv: ToolInvocation) -> Result<ToolResult, copilot_sdk::Error> {
        // 断った理由は、直せるように Copilot にも伝える（内部の誤りの中身は伝えない）
        let out = match self.work.call(&self.name, inv.arguments).await {
            Ok(v) => v,
            Err(e) => json!({ "error": e.to_string() }),
        };
        Ok(ToolResult::Text(out.to_string()))
    }
}

/// Copilot の作業用の、使い捨てのフォルダー。
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> AppResult<Self> {
        let mut id = [0u8; 12];
        getrandom::fill(&mut id).map_err(|e| AppError::Internal(anyhow::anyhow!("{e}")))?;
        let dir = std::env::temp_dir().join(format!("yomu-copilot-{}", crate::auth::hex(&id)));
        std::fs::create_dir(&dir).map_err(|e| AppError::Internal(e.into()))?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(error = %e, "failed to remove the copilot folder");
        }
    }
}

/// Copilot の誤りを、利用者が直せる文にする（中身は記録にだけ残す）。
fn failed(e: &copilot_sdk::Error) -> AppError {
    tracing::warn!(error = %e, "copilot failed");
    let text = e.to_string().to_lowercase();
    let auth = [
        "auth",
        "unauthorized",
        "401",
        "403",
        "login",
        "subscription",
    ]
    .iter()
    .any(|w| text.contains(w));
    AppError::Upstream(if auth {
        "Copilot にログインできませんでした。「LLM 連携」のトークンと、Copilot の契約を確かめてください".into()
    } else {
        "Copilot が途中で止まりました。少し待ってから、もう一度頼んでください".into()
    })
}

async fn drive(work: Work, bin: PathBuf, token: Secret, prompt: String) -> AppResult<()> {
    let dir = Scratch::new()?;
    // サーバーの環境変数（鍵など）は渡さない
    let mut child = tokio::process::Command::new(bin)
        .args([
            "--server",
            "--stdio",
            "--no-auto-update",
            "--auth-token-env",
            "COPILOT_SDK_AUTH_TOKEN",
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &dir.0)
        .env("COPILOT_HOME", &dir.0)
        .env("COPILOT_SDK_AUTH_TOKEN", token.expose())
        .env("COPILOT_DISABLE_KEYTAR", "1")
        .env("COPILOT_TELEMETRY_DISABLED", "true")
        .current_dir(&dir.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            tracing::warn!(error = %e, "failed to start copilot");
            AppError::ServiceUnavailable(
                "Copilot を起動できませんでした（.env の COPILOT_BIN を確かめてください）".into(),
            )
        })?;
    let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else {
        return Err(AppError::Internal(anyhow::anyhow!("copilot has no pipes")));
    };
    let client = Client::from_streams(ClientMode::Empty, stdout, stdin, dir.0.clone())
        .map_err(|e| failed(&e))?;
    client
        .verify_protocol_version()
        .await
        .map_err(|e| failed(&e))?;
    let all = definitions();
    let names: Vec<String> = all.iter().map(|t| format!("custom:{}", t.0)).collect();
    let handlers = all.into_iter().map(|(name, description, schema)| {
        Tool::new(name.clone())
            .with_description(description)
            .with_parameters(schema)
            // 決まりはサーバーの中で確かめる。書くのは下書きだけなので、1 回ごとの確認は要らない
            .with_skip_permission(true)
            .with_handler(Arc::new(Handler {
                name,
                work: work.clone(),
            }))
    });
    let options = CreateSessionOptions::default()
        .with_permissions(|p| p.deny_all_permissions())
        .with_tools(|t| t.with_definitions(handlers).with_available_tools(names));
    let session = client
        .create_session(options)
        .await
        .map_err(|e| failed(&e))?;
    let r = session
        .send_and_wait(MessageOptions::new(prompt).with_wait_timeout(LIMIT))
        .await;
    if let Err(e) = session.disconnect().await {
        tracing::debug!(error = %e, "copilot session did not close cleanly");
    }
    drop(client);
    let _ = child.kill().await;
    r.map(|_| ()).map_err(|e| failed(&e))
}

/// 頼む。始めた作業の番号を返す。
pub async fn start(
    state: &AppState,
    user: &CurrentUser,
    sheaf: i64,
    req: &RunStart,
) -> AppResult<i64> {
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT name, ai <> 0 FROM sheaves WHERE id = ? AND user_id = ?")
            .bind(sheaf)
            .bind(user.id)
            .fetch_optional(&state.db)
            .await?;
    let Some((name, open)) = row else {
        return Err(AppError::NotFound("その Sheaf はありません".into()));
    };
    let who = account(state, user.id).await?;
    check_start(req, who.available, who.registered, open)?;
    agent::require(state, user.id, "yomu_find_papers").await?;
    let bin = state.config.copilot_bin.clone();
    let token = load_token(&state.db, &cipher(state)?, user.id).await?;
    let (Some(bin), Some(token)) = (bin, token) else {
        return Err(AppError::Internal(anyhow::anyhow!("copilot went away")));
    };
    let run = runs::begin_inside(&state.db, user.id, sheaf, COPILOT_AI, now_ms())
        .await?
        .ok_or_else(crate::agent_local::already_running)?;
    crate::audit::note(format!("{COPILOT_AI} / Sheaf {sheaf}（送信を承認）"));
    let prompt = format!(
        "{}\n\n新しい論文は {SEARCH_TOOL} で探せます（arXiv）。finish: true で渡したら、返事を待たずに終わってください。",
        sheaf_prompt(req.task, Some((sheaf, &name)), "")
    );
    let work = Work {
        state: state.clone(),
        user: user.clone(),
        sheaf,
        run,
    };
    let state2 = state.clone();
    let task = tokio::spawn(async move {
        let end = match drive(work, bin, token, prompt).await {
            // 仕上げを知らせずに終わったとき（知らせていれば、記録はもう閉じていて何も足さない）
            Ok(()) => RunEvent::Failed {
                message: "Copilot は、下書きを仕上げずに終わりました".into(),
            },
            Err(e) => RunEvent::Failed {
                message: e.to_string(),
            },
        };
        runs::log(&state2, run, end).await;
    });
    state.running.add(run, task.abort_handle());
    Ok(run)
}

#[cfg(test)]
#[path = "agent_copilot_tests.rs"]
mod tests;
