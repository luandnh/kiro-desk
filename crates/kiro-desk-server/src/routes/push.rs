//! Web Push routes matching `server/src/routes/push.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;

use crate::routes::{json_error, ok_json, parse_optional_json};
use crate::state::AppState;
use crate::util::web_push::{PushNotificationPayload, get_vapid_keys, send_push_notification};

#[derive(Debug, Default, Deserialize)]
pub struct PushEndpointQuery {
    #[serde(default)]
    endpoint: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct PushKeysBody {
    #[serde(default)]
    p256dh: Option<String>,
    #[serde(default)]
    auth: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SubscribeBody {
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    keys: Option<PushKeysBody>,
}

#[derive(Debug, Default, Deserialize)]
struct UnsubscribeBody {
    #[serde(default)]
    endpoint: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushConfigResponse {
    pub supported: bool,
    pub public_key: String,
    pub subscribed: bool,
}

fn is_valid_endpoint(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    let Ok(u) = Url::parse(trimmed) else {
        return false;
    };
    match u.scheme() {
        "https" => true,
        "http" => matches!(u.host_str(), Some("localhost" | "127.0.0.1")),
        _ => false,
    }
}

pub async fn push_config(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PushEndpointQuery>,
) -> Response {
    let keys = match get_vapid_keys(&state.db) {
        Ok(k) => k,
        Err(err) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, err),
    };
    let endpoint = query
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let subscribed = state.db.is_push_subscribed(endpoint).unwrap_or(false);
    (
        StatusCode::OK,
        Json(PushConfigResponse {
            supported: true,
            public_key: keys.public_key,
            subscribed,
        }),
    )
        .into_response()
}

pub async fn push_subscribe(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let req: SubscribeBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(endpoint) = req.endpoint.as_deref().filter(|e| is_valid_endpoint(e)) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Valid https:// (or localhost) endpoint is required",
        );
    };
    let keys = req.keys.unwrap_or_default();
    let p256dh = keys.p256dh.as_deref().map(str::trim).unwrap_or("");
    let auth = keys.auth.as_deref().map(str::trim).unwrap_or("");
    if p256dh.is_empty() || auth.is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "keys.p256dh and keys.auth are required",
        );
    }

    if let Err(err) = state
        .db
        .upsert_push_subscription(endpoint, p256dh, auth, None)
    {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
    }
    ok_json()
}

pub async fn push_unsubscribe(
    State(state): State<Arc<AppState>>,
    Query(query): Query<PushEndpointQuery>,
    body: Bytes,
) -> Response {
    let parsed: UnsubscribeBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let endpoint = parsed
        .endpoint
        .or(query.endpoint)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(endpoint) = endpoint else {
        return json_error(StatusCode::BAD_REQUEST, "endpoint is required");
    };
    if let Err(err) = state.db.delete_push_subscription(&endpoint) {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
    }
    ok_json()
}

pub async fn push_test(State(state): State<Arc<AppState>>) -> Response {
    let result = send_push_notification(
        &state.db,
        &PushNotificationPayload {
            title: "Kiro Desk".to_string(),
            body: "Push notifications are working.".to_string(),
            tag: Some("test".to_string()),
            url: Some("/".to_string()),
        },
    )
    .await;
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "sent": result.sent,
            "failed": result.failed,
            "pruned": result.pruned,
        })),
    )
        .into_response()
}
