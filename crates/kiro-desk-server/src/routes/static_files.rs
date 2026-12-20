//! Static serving of `web/dist` with SPA fallback and cache control headers,
//! matching `server/src/app.ts`.

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kiro_desk_core::confined_file::{confine_to_root, real_confine_to_root};
use tokio_util::io::ReaderStream;

use crate::routes::json_error;
use crate::state::AppState;

fn has_file_extension(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or("");
    if let Some((_, ext)) = last.rsplit_once('.') {
        !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    } else {
        false
    }
}

fn cache_control_for(path: &str) -> Option<&'static str> {
    if path == "/manifest.json" || path.starts_with("/icons/") {
        Some("public, max-age=300")
    } else {
        None
    }
}

async fn serve_file(path: &Path, request_path: &str, method: &Method) -> Response {
    let Ok(meta) = std::fs::metadata(path) else {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    };
    if !meta.is_file() {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    }

    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let content_type = if mime.type_() == "text"
        || mime.essence_str() == "application/javascript"
        || mime.essence_str() == "application/json"
    {
        format!("{}; charset=utf-8", mime.essence_str())
    } else {
        mime.essence_str().to_string()
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, content_type)
        .header(CONTENT_LENGTH, meta.len().to_string());

    if let Some(cc) = cache_control_for(request_path) {
        builder = builder.header(CACHE_CONTROL, cc);
    }

    if *method == Method::HEAD {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let Ok(file) = tokio::fs::File::open(path).await else {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    };
    builder
        .body(Body::from_stream(ReaderStream::new(file)))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub async fn static_or_spa_fallback(
    State(state): State<Arc<AppState>>,
    method: Method,
    uri: Uri,
) -> Response {
    let req_path = uri.path();
    let looks_like_asset = req_path.starts_with("/assets/") || has_file_extension(req_path);

    if req_path.starts_with("/api/") || req_path.starts_with("/ws") {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    }

    let web_dist = &state.config.web_dist;
    if !web_dist.is_dir() {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    }

    if method != Method::GET && method != Method::HEAD {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    }

    // Try exact static asset first (for `/` try `index.html`).
    let rel = req_path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };

    if let Some(candidate) = confine_to_root(web_dist, rel)
        && let Some(real) = real_confine_to_root(web_dist, &candidate)
        && std::fs::metadata(&real).is_ok_and(|m| m.is_file())
    {
        return serve_file(&real, req_path, &method).await;
    }

    if looks_like_asset {
        return json_error(StatusCode::NOT_FOUND, "Not found");
    }

    // SPA fallback to index.html for client-side routes.
    let index_path = web_dist.join("index.html");
    if let Some(real_index) = real_confine_to_root(web_dist, &index_path)
        && std::fs::metadata(&real_index).is_ok_and(|m| m.is_file())
    {
        return serve_file(&real_index, "/index.html", &method).await;
    }

    json_error(StatusCode::NOT_FOUND, "Not found")
}
