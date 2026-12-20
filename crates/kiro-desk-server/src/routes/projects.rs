//! Project CRUD and steering docs routes matching `server/src/routes/projects.ts`.

use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kiro_desk_core::confined_file::{is_within_root, real_confine_ancestor, real_confine_to_root};
use kiro_desk_core::paths::lexical_resolve;
use kiro_desk_core::titles::sanitize_title;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::routes::{json_error, ok_json, parse_json_value, session_error};
use crate::state::AppState;

const STEERING_DIR: &str = ".kiro/steering";
const MAX_DOC_BYTES: usize = 1024 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDocInfo {
    pub name: String,
    pub exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

fn is_project_uuid(id: &str) -> bool {
    id.len() == 36 && Uuid::parse_str(id).is_ok()
}

/// Strict whitelist matching `/^(AGENTS\.md|\.kiro\/steering\/[A-Za-z0-9._-]+\.md)$/`
/// with `..` rejected.
fn is_valid_doc_name(name: &str) -> bool {
    if name.contains("..") {
        return false;
    }
    if name == "AGENTS.md" {
        return true;
    }
    let Some(rest) = name.strip_prefix(".kiro/steering/") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".md") else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn project_cwd(state: &AppState, id: &str) -> Option<PathBuf> {
    if !is_project_uuid(id) {
        return None;
    }
    let project = state.manager.get_project(id).ok().flatten()?;
    let cwd = PathBuf::from(&project.cwd);
    if !is_within_root(&state.config.file_root, &cwd) {
        return None;
    }
    real_confine_to_root(&state.config.file_root, &cwd)?;
    Some(cwd)
}

fn doc_path(file_root: &StdPath, cwd: &StdPath, name: &str) -> Option<PathBuf> {
    let abs = lexical_resolve(cwd, StdPath::new(name));
    if !is_within_root(cwd, &abs) || !real_confine_ancestor(file_root, &abs) {
        return None;
    }
    Some(abs)
}

fn read_doc(file_root: &StdPath, cwd: &StdPath, name: &str) -> ProjectDocInfo {
    let Some(abs) = doc_path(file_root, cwd, name) else {
        return ProjectDocInfo {
            name: name.to_string(),
            exists: false,
            size: None,
            content: None,
        };
    };
    let Ok(meta) = std::fs::metadata(&abs) else {
        return ProjectDocInfo {
            name: name.to_string(),
            exists: false,
            size: None,
            content: None,
        };
    };
    if !meta.is_file() || real_confine_to_root(file_root, &abs).is_none() {
        return ProjectDocInfo {
            name: name.to_string(),
            exists: false,
            size: None,
            content: None,
        };
    }
    let size = meta.len();
    let content = if (size as usize) <= MAX_DOC_BYTES {
        std::fs::read_to_string(&abs).ok()
    } else {
        None
    };
    ProjectDocInfo {
        name: name.to_string(),
        exists: true,
        size: Some(size),
        content,
    }
}

pub async fn list_projects(State(state): State<Arc<AppState>>) -> Response {
    match state.manager.list_projects().await {
        Ok(projects) => (StatusCode::OK, Json(json!({ "projects": projects }))).into_response(),
        Err(err) => session_error(err),
    }
}

pub async fn create_project(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let input = val
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if input.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "cwd is required");
    }

    let cwd = lexical_resolve(&state.config.default_cwd, StdPath::new(input));
    if !is_within_root(&state.config.file_root, &cwd) {
        return json_error(StatusCode::FORBIDDEN, "Path outside allowed root");
    }

    let meta = match std::fs::metadata(&cwd) {
        Ok(m) => m,
        Err(_) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                format!("Folder does not exist: {}", cwd.display()),
            );
        }
    };
    if !meta.is_dir() {
        return json_error(
            StatusCode::BAD_REQUEST,
            format!("Not a folder: {}", cwd.display()),
        );
    }

    if real_confine_to_root(&state.config.file_root, &cwd).is_none() {
        return json_error(StatusCode::FORBIDDEN, "Path outside allowed root");
    }

    let raw_name = val.get("name").and_then(Value::as_str).unwrap_or("");
    let sanitized = sanitize_title(raw_name);
    let name = if !sanitized.is_empty() {
        sanitized
    } else {
        cwd.file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("root")
            .to_string()
    };

    match state
        .manager
        .create_project(&cwd.to_string_lossy(), &name, None)
    {
        Ok(project) => (StatusCode::OK, Json(project)).into_response(),
        Err(err) => session_error(err),
    }
}

pub async fn rename_project(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let raw_name = val.get("name").and_then(Value::as_str).unwrap_or("");
    let name = sanitize_title(raw_name);
    if name.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "name is required");
    }
    if !is_project_uuid(&id) {
        return json_error(StatusCode::NOT_FOUND, format!("Unknown project: {id}"));
    }
    match state.manager.rename_project(&id, &name) {
        Ok(true) => ok_json(),
        Ok(false) => json_error(StatusCode::NOT_FOUND, format!("Unknown project: {id}")),
        Err(err) => session_error(err),
    }
}

pub async fn delete_project(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    if !is_project_uuid(&id) {
        return json_error(StatusCode::NOT_FOUND, format!("Unknown project: {id}"));
    }
    match state.manager.delete_project(&id) {
        Ok(true) => ok_json(),
        Ok(false) => json_error(StatusCode::NOT_FOUND, format!("Unknown project: {id}")),
        Err(err) => session_error(err),
    }
}

pub async fn list_project_docs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(cwd) = project_cwd(&state, &id) else {
        return json_error(StatusCode::NOT_FOUND, format!("Unknown project: {id}"));
    };

    let mut names = vec!["AGENTS.md".to_string()];
    if let Ok(entries) = std::fs::read_dir(cwd.join(STEERING_DIR)) {
        let mut steering: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        steering.sort();
        for entry in steering {
            let rel = format!("{STEERING_DIR}/{entry}");
            if is_valid_doc_name(&rel) {
                names.push(rel);
            }
        }
    }

    let docs: Vec<ProjectDocInfo> = names
        .iter()
        .map(|n| read_doc(&state.config.file_root, &cwd, n))
        .collect();
    (StatusCode::OK, Json(json!({ "docs": docs }))).into_response()
}

pub async fn save_project_doc(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let Some(cwd) = project_cwd(&state, &id) else {
        return json_error(StatusCode::NOT_FOUND, format!("Unknown project: {id}"));
    };

    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let name = val
        .get("path")
        .and_then(Value::as_str)
        .or_else(|| val.get("name").and_then(Value::as_str));
    let Some(name) = name.filter(|n| is_valid_doc_name(n)) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "path must be AGENTS.md or .kiro/steering/<name>.md",
        );
    };
    let Some(content) = val.get("content").and_then(Value::as_str) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "content must be a string under 1 MB",
        );
    };
    if content.len() > MAX_DOC_BYTES {
        return json_error(
            StatusCode::BAD_REQUEST,
            "content must be a string under 1 MB",
        );
    }

    let Some(abs) = doc_path(&state.config.file_root, &cwd, name) else {
        return json_error(StatusCode::FORBIDDEN, "Path outside allowed root");
    };
    if let Some(parent) = abs.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
    }
    // Re-check past symlinks now that the parent directory exists.
    if !real_confine_ancestor(&state.config.file_root, &abs) {
        return json_error(StatusCode::FORBIDDEN, "Path outside allowed root");
    }
    if let Err(err) = std::fs::write(&abs, content.as_bytes()) {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
    }

    let doc = read_doc(&state.config.file_root, &cwd, name);
    (StatusCode::OK, Json(doc)).into_response()
}
