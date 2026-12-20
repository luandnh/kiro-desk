//! Health check route matching `server/src/routes/health.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kiro_version: Option<String>,
    pub live_sessions: usize,
    pub uptime_ms: u64,
}

pub async fn health(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        kiro_version: state.kiro_cli.kiro_version().await,
        live_sessions: state.manager.live_count(),
        uptime_ms: state.uptime_ms(),
    })
}
