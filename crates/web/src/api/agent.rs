//! AI エージェントの設定と、調査の記録の API。

use paper_reader_shared::agent::{
    AgentCall, AgentPolicy, AgentPrefs, AgentReply, AgentSettings, ResearchList, UndoResult,
};
use paper_reader_shared::agent_run::{
    AiSeen, CopilotAccount, CopilotToken, RunStart, RunsResponse,
};
use paper_reader_shared::sheaf::{AgentDraftPut, AgentDraftReply};

use super::{get_json, post_json, send_json, send_without_body};

pub async fn fetch_agent_settings() -> Result<AgentSettings, String> {
    get_json("/api/agent/settings").await
}

pub async fn put_agent_policy(p: &AgentPolicy) -> Result<AgentSettings, String> {
    send_json("PUT", "/api/agent/policy", p).await
}

pub async fn fetch_researches() -> Result<ResearchList, String> {
    get_json("/api/agent/research").await
}

pub async fn undo_research(id: i64) -> Result<UndoResult, String> {
    post_json::<_, ()>(&format!("/api/agent/research/{id}/undo"), None).await
}

pub async fn delete_research(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/agent/research/{id}"), None).await
}

pub async fn put_agent_prefs(p: &AgentPrefs) -> Result<AgentSettings, String> {
    send_json("PUT", "/api/agent/settings", p).await
}

/// WebMCP のツールの呼び出しを、サーバーに渡す。
pub async fn agent_call(
    tool: &str,
    args: serde_json::Value,
    ai: &str,
) -> Result<AgentReply, String> {
    let call = AgentCall {
        tool: tool.to_string(),
        args,
        ai: ai.to_string(),
    };
    post_json("/api/agent/call", Some(&call)).await
}

pub async fn agent_draft(put: &AgentDraftPut) -> Result<AgentDraftReply, String> {
    post_json("/api/agent/draft", Some(put)).await
}

/// AI の作業の記録（新しい順）。
pub async fn fetch_runs(sheaf: i64) -> Result<RunsResponse, String> {
    get_json(&format!("/api/sheaves/{sheaf}/runs")).await
}

pub async fn start_run(sheaf: i64, req: &RunStart) -> Result<RunsResponse, String> {
    post_json(&format!("/api/sheaves/{sheaf}/runs"), Some(req)).await
}

pub async fn fetch_ai_seen() -> Result<Vec<AiSeen>, String> {
    get_json("/api/agent/seen").await
}

pub async fn fetch_copilot() -> Result<CopilotAccount, String> {
    get_json("/api/agent/copilot").await
}

pub async fn put_copilot(token: String) -> Result<CopilotAccount, String> {
    send_json("PUT", "/api/agent/copilot", &CopilotToken { token }).await
}

pub async fn delete_copilot() -> Result<(), String> {
    send_without_body("DELETE", "/api/agent/copilot", None).await
}

pub async fn stop_run(sheaf: i64, run: i64) -> Result<(), String> {
    send_without_body(
        "POST",
        &format!("/api/sheaves/{sheaf}/runs/{run}/stop"),
        None,
    )
    .await
}
