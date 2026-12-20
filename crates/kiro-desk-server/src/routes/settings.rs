//! Settings and tools (MCP servers + skills) routes matching `server/src/routes/settings.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::routes::{json_error, ok_json, parse_optional_json};
use crate::state::AppState;
use crate::util::kiro_cli::{McpServerInfo, McpServerInput, SkillInfo};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kiro_version: Option<String>,
    pub kiro_bin: String,
    pub host: String,
    pub port: u16,
    pub auth_enabled: bool,
    pub file_root: String,
    pub default_cwd: String,
    pub data_dir: String,
    pub config_file: String,
    pub max_live_sessions: usize,
    pub live_sessions: usize,
    pub uptime_ms: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsResponse {
    pub default_agent_id: String,
    pub server: ServerInfo,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EffortUpdate {
    model_id: String,
    level: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateDefaultsRequest {
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    effort: Option<EffortUpdate>,
    #[serde(default)]
    agent_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsResponse {
    pub mcp_servers: Vec<McpServerInfo>,
    pub skills: Vec<SkillInfo>,
}

#[derive(Debug, Default, Deserialize)]
struct SetDisabledRequest {
    #[serde(default)]
    disabled: Option<bool>,
}

pub async fn get_settings(State(state): State<Arc<AppState>>) -> Json<SettingsResponse> {
    let (default_agent, kiro_version) = tokio::join!(
        state.kiro_cli.configured_default_agent(),
        state.kiro_cli.kiro_version()
    );
    let default_agent_id = default_agent.unwrap_or_else(|| state.config.default_agent.clone());
    Json(SettingsResponse {
        default_agent_id,
        server: ServerInfo {
            version: state.version.clone(),
            kiro_version,
            kiro_bin: state.config.kiro_bin.clone(),
            host: state.config.host.clone(),
            port: state.config.port,
            auth_enabled: state.auth_enabled(),
            file_root: state.config.file_root.to_string_lossy().into_owned(),
            default_cwd: state.config.default_cwd.to_string_lossy().into_owned(),
            data_dir: state
                .config
                .kiro_desk_data_dir
                .to_string_lossy()
                .into_owned(),
            config_file: state.config.config_file.to_string_lossy().into_owned(),
            max_live_sessions: state.config.max_live_sessions,
            live_sessions: state.manager.live_count(),
            uptime_ms: state.uptime_ms(),
        },
    })
}

pub async fn update_defaults(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let req: UpdateDefaultsRequest = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    if let Some(agent_id) = req.agent_id {
        let agents = state.kiro_cli.list_agents().await;
        if !agents.iter().any(|a| a.id == agent_id) {
            return json_error(
                StatusCode::BAD_REQUEST,
                format!("Unknown agent: {agent_id}"),
            );
        }
        if let Err(err) = state.kiro_cli.set_default_agent(&agent_id).await {
            return json_error(StatusCode::BAD_REQUEST, err);
        }
    }
    if let Some(model_id) = req.model_id
        && let Err(err) = state.kiro_cli.set_default_model(&model_id).await
    {
        return json_error(StatusCode::BAD_REQUEST, err);
    }
    if let Some(effort) = req.effort
        && let Err(err) = state
            .kiro_cli
            .set_default_effort(&effort.model_id, &effort.level)
            .await
    {
        return json_error(StatusCode::BAD_REQUEST, err);
    }

    ok_json()
}

pub async fn get_tools(State(state): State<Arc<AppState>>) -> Response {
    let mcp_servers = match state.kiro_cli.list_mcp_servers() {
        Ok(list) => list,
        Err(err) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, err),
    };
    let skills = state.kiro_cli.list_skills();
    (
        StatusCode::OK,
        Json(ToolsResponse {
            mcp_servers,
            skills,
        }),
    )
        .into_response()
}

pub async fn add_mcp_server(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let input: McpServerInput = match parse_optional_json(&body) {
        Ok(i) => i,
        Err(resp) => return resp,
    };
    match state.kiro_cli.add_mcp_server(input) {
        Ok(()) => ok_json(),
        Err(err) => json_error(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn set_mcp_server_disabled(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    body: Bytes,
) -> Response {
    let req: SetDisabledRequest = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state
        .kiro_cli
        .set_mcp_server_disabled(&name, req.disabled == Some(true))
    {
        Ok(()) => ok_json(),
        Err(err) => json_error(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn remove_mcp_server(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Response {
    match state.kiro_cli.remove_mcp_server(&name) {
        Ok(()) => ok_json(),
        Err(err) => json_error(StatusCode::BAD_REQUEST, err),
    }
}
