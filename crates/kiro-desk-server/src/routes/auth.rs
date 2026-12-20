//! Authentication routes and middleware matching `server/src/routes/auth.ts`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, Extension, Path, Query, Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, RETRY_AFTER, SET_COOKIE, USER_AGENT};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kiro_desk_core::auth::{
    DeviceInfo, LoginStore, extract_bearer_or_query_token, extract_session_cookie_from_header,
    secret_matches,
};
use kiro_desk_core::rate_limit::LimitDecision;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::routes::{json_error, parse_optional_json};
use crate::state::{AppState, format_clear_session_cookie, format_session_set_cookie};

#[derive(Debug, Default, Deserialize)]
struct LoginBody {
    #[serde(default)]
    token: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LoginQuery {
    #[serde(default)]
    token: Option<String>,
}

#[derive(Debug, Serialize)]
struct DevicesResponse {
    devices: Vec<DeviceInfo>,
}

fn header_str<'a>(headers: &'a HeaderMap, name: &axum::http::HeaderName) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn is_https_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|proto| {
            proto
                .split(',')
                .next()
                .is_some_and(|first| first.trim().eq_ignore_ascii_case("https"))
        })
}

/// Auth middleware applied to `/api/*` routes. Allows `/api/health`, `/api/login`, and
/// any request when auth is disabled (empty token).
pub async fn require_auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }
    if path == "/api/health" || path == "/api/login" {
        return next.run(req).await;
    }
    if !state.auth_enabled() {
        return next.run(req).await;
    }
    let cookie_header = header_str(req.headers(), &COOKIE);
    if state.has_valid_session(cookie_header) {
        return next.run(req).await;
    }
    json_error(StatusCode::UNAUTHORIZED, "Unauthorized: log in first")
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Query(query): Query<LoginQuery>,
    body: Bytes,
) -> Response {
    let parsed: LoginBody = match parse_optional_json(&body) {
        Ok(b) => b,
        Err(resp) => return resp,
    };

    // Keyed on the socket address, never X-Forwarded-For (spoofable).
    let client_key = connect_info
        .map(|Extension(ConnectInfo(addr))| addr.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());

    if state.auth_enabled() {
        if let LimitDecision::Denied {
            retry_after_seconds,
        } = state.login_limiter.check(&client_key)
        {
            let mut resp = json_error(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Too many attempts; try again in {retry_after_seconds}s"),
            );
            if let Ok(val) = HeaderValue::from_str(&retry_after_seconds.to_string()) {
                resp.headers_mut().insert(RETRY_AFTER, val);
            }
            return resp;
        }

        let supplied = parsed.token.or_else(|| {
            extract_bearer_or_query_token(
                header_str(&headers, &AUTHORIZATION),
                query.token.as_deref(),
            )
        });

        if !secret_matches(supplied.as_deref(), &state.config.token) {
            state.login_limiter.fail(&client_key);
            return json_error(StatusCode::UNAUTHORIZED, "Invalid token");
        }
        state.login_limiter.succeed(&client_key);
    }

    let ua = header_str(&headers, &USER_AGENT);
    let (token, _) = match LoginStore::new(&state.db).create(ua) {
        Ok(created) => created,
        Err(err) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    };

    let secure = is_https_request(&headers);
    let set_cookie = format_session_set_cookie(&token, secure);
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(val) = HeaderValue::from_str(&set_cookie) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    resp
}

pub async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let token = extract_session_cookie_from_header(header_str(&headers, &COOKIE));
    let _ = LoginStore::new(&state.db).revoke_token(token.as_deref());
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(val) = HeaderValue::from_str(&format_clear_session_cookie()) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    resp
}

pub async fn list_devices(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let token = extract_session_cookie_from_header(header_str(&headers, &COOKIE));
    match LoginStore::new(&state.db).list(token.as_deref()) {
        Ok(devices) => (StatusCode::OK, Json(DevicesResponse { devices })).into_response(),
        Err(err) => json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

pub async fn revoke_device(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let token = extract_session_cookie_from_header(header_str(&headers, &COOKIE));
    let store = LoginStore::new(&state.db);
    let is_current = store
        .list(token.as_deref())
        .ok()
        .and_then(|list| list.into_iter().find(|d| d.current))
        .is_some_and(|d| d.id == id);

    let removed = match store.revoke_id(&id) {
        Ok(r) => r,
        Err(err) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    };

    let mut resp = (StatusCode::OK, Json(json!({ "ok": removed }))).into_response();
    if is_current && let Ok(val) = HeaderValue::from_str(&format_clear_session_cookie()) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    resp
}

pub async fn logout_all(State(state): State<Arc<AppState>>) -> Response {
    let _ = LoginStore::new(&state.db).revoke_all();
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(val) = HeaderValue::from_str(&format_clear_session_cookie()) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    resp
}
