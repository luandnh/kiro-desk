//! Axum HTTP route modules matching `server/src/routes/*.ts`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kiro_desk_core::confined_file::ConfineFailure;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::session::SessionError;

pub mod agents;
pub mod analytics;
pub mod auth;
pub mod chats;
pub mod external;
pub mod file_preview;
pub mod fs;
pub mod git;
pub mod health;
pub mod models;
pub mod projects;
pub mod push;
pub mod settings;
pub mod static_files;
pub mod subagents;
pub mod uploads;
pub mod workspace;

pub fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

pub fn ok_json() -> Response {
    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

pub fn confine_error(failure: ConfineFailure) -> Response {
    let status = StatusCode::from_u16(failure.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    json_error(status, failure.error)
}

pub fn session_error(err: SessionError) -> Response {
    let status =
        StatusCode::from_u16(err.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    json_error(status, err.to_string())
}

pub fn session_error_with_status(status: StatusCode, err: SessionError) -> Response {
    json_error(status, err.to_string())
}

/// Parses an optional JSON body: empty body yields `T::default()`.
pub fn parse_optional_json<T: DeserializeOwned + Default>(body: &Bytes) -> Result<T, Response> {
    if body.is_empty() || body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(T::default());
    }
    serde_json::from_slice(body)
        .map_err(|e| json_error(StatusCode::BAD_REQUEST, format!("Invalid JSON body: {e}")))
}

/// Parses a JSON body into `serde_json::Value`, defaulting an empty body to `{}`.
pub fn parse_json_value(body: &Bytes) -> Result<Value, Response> {
    if body.is_empty() || body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    serde_json::from_slice(body)
        .map_err(|e| json_error(StatusCode::BAD_REQUEST, format!("Invalid JSON body: {e}")))
}
