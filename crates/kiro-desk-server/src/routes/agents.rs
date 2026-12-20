//! Agents route matching `server/src/routes/agents.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::protocol::AgentMode;
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentsResponse {
    pub agents: Vec<AgentMode>,
    pub default_agent_id: String,
}

pub async fn list_agents(State(state): State<Arc<AppState>>) -> Json<AgentsResponse> {
    let (agents, configured) = tokio::join!(
        state.kiro_cli.list_agents(),
        state.kiro_cli.configured_default_agent()
    );
    let default_agent_id = configured.unwrap_or_else(|| state.config.default_agent.clone());
    Json(AgentsResponse {
        agents,
        default_agent_id,
    })
}
