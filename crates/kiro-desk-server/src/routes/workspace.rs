//! Workspace file tree, BFS file index, download, and preview routes,
//! matching `server/src/routes/workspace.ts`.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, SecondsFormat, Utc};
use kiro_desk_core::confined_file::{
    DirentKind, RequireKind, classify_dirent, resolve_chat_path, workspace_not_found,
};
use serde::{Deserialize, Serialize};
use tokio_util::io::ReaderStream;

use crate::routes::file_preview::send_file_preview;
use crate::routes::{confine_error, json_error};
use crate::state::AppState;
use crate::util::filekind::mime_for_ext;

const MAX_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
const IGNORED_DIRS: &[&str] = &[".git", "node_modules", "dist", ".worktrees"];
const MAX_FILE_INDEX_DEPTH: usize = 6;
const MAX_FILE_INDEX_VISITED: usize = 2000;
const DEFAULT_FILE_INDEX_LIMIT: usize = 500;

#[derive(Debug, Default, Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct PreviewQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    raw: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct FilesQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    #[serde(rename = "type")]
    pub entry_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeResponse {
    pub cwd: String,
    pub relative_to: String,
    pub entries: Vec<FileEntry>,
}

#[derive(Debug, Serialize)]
pub struct WorkspaceFileListResponse {
    pub files: Vec<String>,
    pub truncated: bool,
}

fn rfc5987_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn ascii_safe_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub async fn get_tree(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
) -> Response {
    let cwd = match state.manager.get_chat_cwd(&id).await {
        Ok(c) => c,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "Chat not found"),
    };
    let resolved = match resolve_chat_path(
        &cwd,
        &state.config.file_root,
        query.path.as_deref(),
        RequireKind::Directory,
    ) {
        Ok(r) => r,
        Err(f) => return confine_error(f),
    };

    let read_dir = match std::fs::read_dir(&resolved.real) {
        Ok(rd) => rd,
        Err(_) => return confine_error(workspace_not_found(&resolved.cwd)),
    };

    let real_roots = [state.config.file_root.clone()];
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let os_name = item.file_name();
        let Some(target) = classify_dirent(&resolved.real, &os_name, &ft, &real_roots) else {
            continue;
        };
        let name = os_name.to_string_lossy().into_owned();
        let entry_rel = if resolved.relative.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", resolved.relative)
        };

        match target.kind {
            DirentKind::Directory => {
                entries.push(FileEntry {
                    name,
                    path: entry_rel,
                    entry_type: "directory",
                    size: None,
                    modified_at: None,
                });
            }
            DirentKind::File => {
                if let Ok(meta) = std::fs::metadata(&target.real) {
                    let modified_at = meta.modified().ok().map(|t| {
                        let dt: DateTime<Utc> = t.into();
                        dt.to_rfc3339_opts(SecondsFormat::Millis, true)
                    });
                    entries.push(FileEntry {
                        name,
                        path: entry_rel,
                        entry_type: "file",
                        size: Some(meta.len()),
                        modified_at,
                    });
                }
            }
        }
    }

    entries.sort_by(|a, b| {
        if a.entry_type != b.entry_type {
            if a.entry_type == "directory" {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        } else {
            a.name.cmp(&b.name)
        }
    });

    (
        StatusCode::OK,
        Json(TreeResponse {
            cwd: resolved.cwd.to_string_lossy().into_owned(),
            relative_to: resolved.relative,
            entries,
        }),
    )
        .into_response()
}

pub async fn list_workspace_files(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FilesQuery>,
) -> Response {
    let cwd = match state.manager.get_chat_cwd(&id).await {
        Ok(c) => c,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "Chat not found"),
    };
    let resolved = match resolve_chat_path(
        &cwd,
        &state.config.file_root,
        Some(""),
        RequireKind::Directory,
    ) {
        Ok(r) => r,
        Err(f) => return confine_error(f),
    };

    let filter = query.q.as_deref().unwrap_or("").trim().to_lowercase();
    let limit = query
        .limit
        .as_deref()
        .and_then(|s| s.parse::<usize>().ok())
        .map(|n| n.clamp(1, MAX_FILE_INDEX_VISITED))
        .unwrap_or(DEFAULT_FILE_INDEX_LIMIT);

    let real_roots = [state.config.file_root.clone()];
    let mut files = Vec::new();
    let mut truncated = false;
    let mut visited = 0usize;
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    seen_dirs.insert(resolved.real.clone());
    let mut queue: VecDeque<(PathBuf, String, usize)> = VecDeque::new();
    queue.push_back((resolved.real.clone(), String::new(), 0));

    while let Some((real_dir, rel_dir, depth)) = queue.pop_front() {
        let read_dir = match std::fs::read_dir(&real_dir) {
            Ok(rd) => rd,
            Err(_) => {
                if depth == 0 {
                    return confine_error(workspace_not_found(&resolved.cwd));
                }
                continue;
            }
        };

        let mut dirents: Vec<_> = read_dir.flatten().collect();
        dirents.sort_by_key(|d| d.file_name());

        for d in dirents {
            if visited >= MAX_FILE_INDEX_VISITED {
                truncated = true;
                break;
            }
            visited += 1;

            let Ok(ft) = d.file_type() else {
                continue;
            };
            let os_name = d.file_name();
            let name = os_name.to_string_lossy().into_owned();
            if ft.is_dir() && IGNORED_DIRS.contains(&name.as_str()) {
                continue;
            }

            let Some(target) = classify_dirent(&real_dir, &os_name, &ft, &real_roots) else {
                continue;
            };

            let rel_path = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };

            if target.kind == DirentKind::Directory {
                if IGNORED_DIRS.contains(&name.as_str()) {
                    continue;
                }
                if depth < MAX_FILE_INDEX_DEPTH && seen_dirs.insert(target.real.clone()) {
                    queue.push_back((target.real, rel_path, depth + 1));
                }
                continue;
            }

            if filter.is_empty() || rel_path.to_lowercase().contains(&filter) {
                if files.len() >= limit {
                    truncated = true;
                    break;
                }
                files.push(rel_path);
            }
        }
        if truncated {
            break;
        }
    }

    (
        StatusCode::OK,
        Json(WorkspaceFileListResponse { files, truncated }),
    )
        .into_response()
}

pub async fn download_file(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
) -> Response {
    let cwd = match state.manager.get_chat_cwd(&id).await {
        Ok(c) => c,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "Chat not found"),
    };
    let resolved = match resolve_chat_path(
        &cwd,
        &state.config.file_root,
        query.path.as_deref(),
        RequireKind::File,
    ) {
        Ok(r) => r,
        Err(f) => return confine_error(f),
    };

    let size = resolved.metadata.len();
    if size > MAX_DOWNLOAD_BYTES {
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "File too large ({:.1} MB, max 100 MB)",
                (size as f64) / (1024.0 * 1024.0)
            ),
        );
    }

    let ext = resolved
        .real
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let filename = resolved
        .real
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    let ascii = ascii_safe_filename(filename);
    let encoded = rfc5987_encode(filename);

    let file = match tokio::fs::File::open(&resolved.real).await {
        Ok(f) => f,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };
    let stream = ReaderStream::new(file);

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime_for_ext(&ext))
        .header(
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"),
        )
        .header(CONTENT_LENGTH, size.to_string())
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub async fn preview_file(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<PreviewQuery>,
    headers: HeaderMap,
) -> Response {
    let cwd = match state.manager.get_chat_cwd(&id).await {
        Ok(c) => c,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "Chat not found"),
    };
    let resolved = match resolve_chat_path(
        &cwd,
        &state.config.file_root,
        query.path.as_deref(),
        RequireKind::File,
    ) {
        Ok(r) => r,
        Err(f) => return confine_error(f),
    };

    send_file_preview(
        &headers,
        query.raw.as_deref(),
        &resolved.real,
        &resolved.metadata,
    )
    .await
}
