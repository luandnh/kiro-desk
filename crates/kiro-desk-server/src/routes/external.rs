//! External session discovery, transcript preview, and adoption routes,
//! matching `server/src/routes/external.ts`.

use std::str::FromStr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use kiro_desk_core::external_sessions::{ExternalOrigin, ListExternalOptions};
use kiro_desk_core::paths::is_valid_session_id;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::routes::{json_error, session_error};
use crate::session::SessionError;
use crate::state::AppState;

const DEFAULT_PAGE: usize = 100;
const MAX_PAGE: usize = 500;
const MAX_ID_LENGTH: usize = 64;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalListQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    include_empty: Option<String>,
    #[serde(default)]
    include_subagents: Option<String>,
    #[serde(default)]
    limit: Option<String>,
    #[serde(default)]
    offset: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ExternalTranscriptQuery {
    #[serde(default)]
    offset: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

fn flag(v: Option<&str>) -> bool {
    matches!(v, Some("true" | "1"))
}

pub async fn list_external_sessions(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ExternalListQuery>,
) -> Response {
    let origins = match query.origin.as_deref() {
        None => None,
        Some(raw) => {
            let mut parsed = Vec::new();
            for part in raw.split(',') {
                match ExternalOrigin::from_str(part) {
                    Ok(o) => parsed.push(o),
                    Err(()) => {
                        return json_error(
                            StatusCode::BAD_REQUEST,
                            "origin must be one or more of ide, terminal, desk, other",
                        );
                    }
                }
            }
            Some(parsed)
        }
    };

    let opts = ListExternalOptions {
        bound_ids: Default::default(),
        q: query.q,
        origins,
        cwd: query.cwd.filter(|s| !s.is_empty()),
        include_empty: flag(query.include_empty.as_deref()),
        include_subagents: flag(query.include_subagents.as_deref()),
        limit: query.limit.as_deref().and_then(|s| s.parse::<usize>().ok()),
        offset: query
            .offset
            .as_deref()
            .and_then(|s| s.parse::<usize>().ok()),
    };

    match state.manager.list_external_sessions(opts) {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(err) => session_error(err),
    }
}

pub async fn get_external_transcript(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    Query(query): Query<ExternalTranscriptQuery>,
) -> Response {
    if session_id.len() > MAX_ID_LENGTH || !is_valid_session_id(&session_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid session id");
    }

    let offset = match query.offset.as_deref() {
        None => Some(0i64),
        Some(s) => s.parse::<i64>().ok().filter(|&v| v >= 0),
    };
    let limit = match query.limit.as_deref() {
        None => Some(DEFAULT_PAGE as i64),
        Some(s) => s.parse::<i64>().ok().filter(|&v| v > 0),
    };
    let (Some(offset), Some(limit)) = (offset, limit) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "offset (>=0) and limit (>0) must be numbers",
        );
    };

    match state.manager.get_external_transcript(
        &session_id,
        offset as usize,
        (limit as usize).min(MAX_PAGE),
    ) {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(SessionError::NotFound(_)) => json_error(
            StatusCode::NOT_FOUND,
            format!("Unknown session: {session_id}"),
        ),
        Err(err) => session_error(err),
    }
}

pub async fn adopt_external_session(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
) -> Response {
    if session_id.len() > MAX_ID_LENGTH || !is_valid_session_id(&session_id) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid session id");
    }
    match state.manager.adopt_external_session(&session_id).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(SessionError::Adopt(err)) => {
            let status = StatusCode::from_u16(err.code.http_status())
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut obj = Map::new();
            obj.insert("error".to_string(), Value::String(err.message));
            if let Some(chat_id) = err.chat_id {
                obj.insert("chatId".to_string(), Value::String(chat_id));
            }
            if let Some(lease) = err.lease {
                obj.insert(
                    "lease".to_string(),
                    json!({ "clientName": lease.client_name, "pid": lease.pid }),
                );
            }
            (status, Json(Value::Object(obj))).into_response()
        }
        Err(err) => session_error(err),
    }
}
