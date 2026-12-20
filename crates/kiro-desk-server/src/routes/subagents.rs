//! Subagent routes matching `server/src/routes/subagents.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::routes::session_error_with_status;
use crate::state::AppState;

pub async fn list_subagents(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    match state.manager.get_subagents(&id) {
        Ok(subagents) => (StatusCode::OK, Json(json!({ "subagents": subagents }))).into_response(),
        Err(err) => session_error_with_status(StatusCode::NOT_FOUND, err),
    }
}

pub async fn get_subagent_detail(
    State(state): State<Arc<AppState>>,
    Path((id, subagent_id)): Path<(String, String)>,
) -> Response {
    match state.manager.get_subagent_detail(&id, &subagent_id) {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error_with_status(StatusCode::NOT_FOUND, err),
    }
}
