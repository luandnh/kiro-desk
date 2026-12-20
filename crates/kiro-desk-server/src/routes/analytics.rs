//! Usage analytics route matching `server/src/routes/analytics.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::routes::session_error;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
pub struct AnalyticsQuery {
    #[serde(default)]
    days: Option<String>,
}

pub async fn usage_analytics(
    State(state): State<Arc<AppState>>,
    Query(query): Query<AnalyticsQuery>,
) -> Response {
    let days = query
        .days
        .as_deref()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(30);
    match state.manager.get_usage_analytics(Some(days)) {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(err) => session_error(err),
    }
}
