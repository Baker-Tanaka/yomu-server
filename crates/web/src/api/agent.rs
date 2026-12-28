//! AI エージェントの設定と、調査の記録の API。

use paper_reader_shared::agent::{AgentPolicy, AgentSettings, ResearchList, UndoResult};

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
