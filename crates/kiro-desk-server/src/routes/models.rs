//! Models route matching `server/src/routes/models.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::routes::json_error;
use crate::state::AppState;
use crate::util::kiro_cli::ModelInfo;

#[derive(Debug, Serialize)]
pub struct ModelsResponse {
    pub models: Vec<ModelInfo>,
}

pub async fn list_models(State(state): State<Arc<AppState>>) -> Response {
    match state.kiro_cli.list_models().await {
        Ok(models) => (StatusCode::OK, Json(ModelsResponse { models })).into_response(),
        Err(err) => json_error(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}
