//! ブラウザーの AI エージェント（WebMCP）のツールの入口（`/api/agent/*`）。
//!
//! - assets/webmcp.js のツールは全部ここを通る。渡してよい範囲・一時停止・管理者の決まり・情報の区分を、サーバーで確かめる
//! - 社外秘・極秘のものは、題名も、あることも知らせない
//! - 渡したものの短い説明を操作の記録に残す（質問の文・検索の言葉は残さない）

use std::collections::HashSet;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use paper_reader_shared::agent::{
    AgentCall, AgentPolicy, AgentPrefs, AgentReply, AgentScope, AgentSettings, UPDATE_SHEAF_TOOL,
    agent_name, check_tool, may_hand_over, outside_name,
};
use paper_reader_shared::agent_run::RunEvent;
use paper_reader_shared::sheaf::{AgentDraftPut, AgentDraftReply};
use paper_reader_shared::sheaf_body::{changes, conflicts};
use sqlx::SqlitePool;

use crate::app_settings;
use crate::auth::CurrentUser;
use crate::clock::{now_ms, now_secs};
use crate::error::{AppError, AppResult, json_body};
use crate::{AppState, agent_tools, passages, runs, secrecy, sheaf_draft};

const POLICY_KEY: &str = "agent";

// ───────────── 設定 ─────────────

async fn load_settings(pool: &SqlitePool, user_id: i64) -> sqlx::Result<AgentSettings> {
    let json: Option<String> = sqlx::query_scalar("SELECT json FROM agent_prefs WHERE user_id = ?")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    // 読めない設定は、いちばん狭い既定にする
    let prefs = json
        .and_then(|j| serde_json::from_str::<AgentPrefs>(&j).ok())
        .unwrap_or_default();
    Ok(AgentSettings {
        prefs,
        policy: app_settings::load::<AgentPolicy>(pool, POLICY_KEY).await?,
    })
}

/// ツールを使ってよいか確かめる（だめなら 403）。
pub async fn require(state: &AppState, user_id: i64, tool: &str) -> AppResult<AgentSettings> {
    let s = load_settings(&state.db, user_id).await?;
    check_tool(tool, &s).map_err(AppError::Forbidden)?;
    Ok(s)
}

/// `GET /api/agent/settings`
pub async fn get_settings(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<AgentSettings>> {
    Ok(Json(load_settings(&state.db, user.id).await?))
}

/// `PUT /api/agent/settings` — 自分の範囲と一時停止。
pub async fn put_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentPrefs>, JsonRejection>,
) -> AppResult<Json<AgentSettings>> {
    let prefs = json_body(body)?;
    let json = serde_json::to_string(&prefs).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO agent_prefs (user_id, json, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(user_id) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
    )
    .bind(user.id)
    .bind(json)
    .bind(now_secs())
    .execute(&state.db)
    .await?;
    crate::audit::note(format!(
        "AI エージェントに渡す範囲: {}{}",
        prefs.scope.label(),
        if prefs.paused { "・一時停止" } else { "" }
    ));
    Ok(Json(load_settings(&state.db, user.id).await?))
}

/// `PUT /api/agent/policy` — サーバー全体の決まり（Web アプリのアドミンだけ）。
pub async fn put_policy(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentPolicy>, JsonRejection>,
) -> AppResult<Json<AgentSettings>> {
    user.require_admin()?;
    let p = json_body(body)?;
    app_settings::save(&state.db, POLICY_KEY, &p).await?;
    crate::audit::note(format!(
        "AI エージェントの決まり: {}・上限は{}",
        if p.enabled {
            "使える"
        } else {
            "使えない"
        },
        p.max_scope.label()
    ));
    Ok(Json(load_settings(&state.db, user.id).await?))
}

// ───────────── 区分 ─────────────

/// 渡してはいけないものの鍵。
pub(crate) async fn hidden(pool: &SqlitePool, user_id: i64) -> sqlx::Result<HashSet<String>> {
    Ok(secrecy::list_for(pool, user_id)
        .await?
        .into_iter()
        .filter(|(_, l)| !may_hand_over(Some(*l)))
        .map(|(k, _)| k)
        .collect())
}

// ───────────── 入口 ─────────────

/// `POST /api/agent/call` — 読むツールと質問。
pub async fn post_call(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentCall>, JsonRejection>,
) -> AppResult<Json<AgentReply>> {
    let mut call = json_body(body)?;
    call.ai = outside_name(&call.ai);
    Ok(Json(call_tool(&state, &user, &call).await?))
}

/// 読む道具と質問の本体（WebMCP と Copilot で同じ）。
pub(crate) async fn call_tool(
    state: &AppState,
    user: &CurrentUser,
    call: &AgentCall,
) -> AppResult<AgentReply> {
    let label = paper_reader_shared::agent::agent_tool(&call.tool)
        .map_or("知らないツール", |t| t.label);
    let who = format!("{} / {label}", agent_name(&call.ai));
    // 断った・失敗したときも、何をしようとしたかを残す
    crate::audit::note(&who);
    let scope = require(state, user.id, &call.tool).await?.scope();
    let (pool, args) = (&state.db, &call.args);
    let reply = match call.tool.as_str() {
        "yomu_read_sheaf" => agent_tools::read_sheaf(pool, user, args, scope).await?,
        "yomu_find_papers" => agent_tools::find_papers(pool, user, args).await?,
        "yomu_read_paper" => {
            let query = agent_tools::text(args, "query");
            // 本文を渡せるときだけ、近い段落を探す（埋め込みが使えなければ、要点だけを返す）
            let vector = if scope >= AgentScope::Excerpts && !query.is_empty() {
                passages::embed_query(state, &query).await.ok()
            } else {
                None
            };
            agent_tools::read_paper(pool, user.id, args, scope, vector.as_deref()).await?
        }
        "yomu_ask" => agent_tools::ask(state, user, args, scope).await?,
        _ => {
            return Err(AppError::BadRequest(
                "このツールは別の入口で使います".into(),
            ));
        }
    };
    crate::audit::note(format!("{who} → {}", reply.passed));
    log_call(state, user.id, call, &reply).await;
    Ok(reply)
}

/// 読むツールの動きを、作業台の記録に入れる（どの Sheaf の作業か分かるときだけ）。
async fn log_call(state: &AppState, user_id: i64, call: &AgentCall, reply: &AgentReply) {
    let ai = agent_name(&call.ai);
    // 道具が持ち主を確かめたのと同じ番号だけを使う
    let id = agent_tools::sheaf_id(&call.args);
    let result = match (call.tool.as_str(), id) {
        // 論文を読むツールは Sheaf の番号を持たないので、続いている作業に入れる
        ("yomu_read_paper", _) => runs::latest(&state.db, user_id, &ai, now_ms()).await,
        (_, 0) => return,
        _ => runs::current(&state.db, user_id, id, &ai, now_ms())
            .await
            .map(Some),
    };
    let run = match result {
        Ok(Some(run)) => run,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(error = %e, "failed to log the agent run");
            return;
        }
    };
    // Sheaf を読んだら、渡した論文を台に並べる（渡していない社外秘のものは入らない）
    if call.tool == "yomu_read_sheaf" {
        for p in reply.result["papers"].as_array().into_iter().flatten() {
            let paper = RunEvent::Paper {
                key: agent_tools::text(p, "id"),
                title: agent_tools::text(p, "title"),
            };
            runs::log_once(state, run, paper).await;
        }
    }
    let paper = agent_tools::text(&call.args, "id");
    if call.tool == "yomu_read_paper" && !paper.is_empty() {
        let key = sheaf_draft::key_of(&paper);
        runs::log(state, run, RunEvent::Reading { key }).await;
    }
}

/// `POST /api/agent/draft` — AI が Sheaf の下書きに書く（反映は利用者がする）。
pub async fn post_draft(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentDraftPut>, JsonRejection>,
) -> AppResult<Json<AgentDraftReply>> {
    let mut req = json_body(body)?;
    req.draft.ai = outside_name(&req.draft.ai);
    Ok(Json(write_draft(&state, &user, req).await?))
}

/// 下書きに書く道具の本体（WebMCP と Copilot で同じ）。
pub(crate) async fn write_draft(
    state: &AppState,
    user: &CurrentUser,
    req: AgentDraftPut,
) -> AppResult<AgentDraftReply> {
    let who = format!(
        "{} / Sheaf {} の下書き",
        agent_name(&req.draft.ai),
        req.sheaf_id
    );
    crate::audit::note(&who);
    let scope = require(state, user.id, UPDATE_SHEAF_TOOL).await?.scope();
    let id = req.sheaf_id;
    let (sent, finish) = (req.draft.clone(), req.finish);
    let w = sheaf_draft::write(&state.db, user, req).await?;
    match runs::current(&state.db, user.id, id, &agent_name(&sent.ai), now_ms()).await {
        Ok(run) => {
            for e in runs::draft_events(&sent, &w.state.draft, finish) {
                runs::log(state, run, e).await;
            }
        }
        Err(e) => tracing::warn!(error = %e, "failed to log the agent run"),
    }
    crate::audit::note(format!(
        "{who}（案 {}。論文 {}・表 {} マス）",
        w.state.revision,
        w.state.draft.papers.len(),
        w.state.draft.cells.len()
    ));
    draft_reply(&state.db, user, id, w, scope).await
}

/// 外の AI への返事。この Mac の AI が社外秘の論文から書いたマスは、数にも入れない。
pub(crate) async fn draft_reply(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    w: sheaf_draft::Written,
    scope: AgentScope,
) -> AppResult<AgentDraftReply> {
    let (now, _) = crate::sheaf_content::load_body(pool, id).await?;
    let closed = hidden(pool, user.id).await?;
    let mut d = w.state.draft;
    d.cells.retain(|c| !closed.contains(&c.paper));
    Ok(AgentDraftReply {
        // 照合の結果から本文の中身を探れるので、抜粋を渡してよいときだけ返す
        checks: (scope >= AgentScope::Excerpts).then(|| {
            d.cells
                .iter()
                .map(|c| (c.paper.clone(), c.column.clone(), c.check))
                .collect()
        }),
        papers: d.papers.len(),
        cells: d.cells.len(),
        unverified: d.cells.iter().filter(|c| c.unverified()).count(),
        conflicts: conflicts(&now, &w.state.base, &d).len(),
        changed: changes(&now, &d)
            .into_iter()
            .filter(|c| !c.id.contains(':'))
            .map(|c| c.label)
            .collect(),
        name: w.name,
        seq: w.seq,
        revision: w.state.revision,
        rejected: w.rejected,
    })
}
