//! Filesystem directory picker and confined absolute file preview/download routes,
//! matching `server/src/routes/fs.ts`.

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kiro_desk_core::confined_file::{
    DirentKind, RequireKind, absolute_roots, classify_dirent, resolve_absolute_path,
};
use kiro_desk_core::paths::lexical_resolve;
use serde::{Deserialize, Serialize};
use tokio_util::io::ReaderStream;

use crate::routes::file_preview::send_file_preview;
use crate::routes::{confine_error, json_error};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
pub struct DirsQuery {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct FsFileQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    download: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    pub dir: String,
    pub entries: Vec<String>,
    pub target: String,
    pub target_kind: &'static str,
}

pub async fn list_dirs(
    State(state): State<Arc<AppState>>,
    Query(query): Query<DirsQuery>,
) -> Response {
    let input = query.path.as_deref().unwrap_or("").trim();
    let base = &state.config.default_cwd;

    let ends_with_sep = input.ends_with('/');
    let resolved = if input.is_empty() {
        lexical_resolve(base, Path::new(""))
    } else {
        lexical_resolve(base, Path::new(input))
    };

    let (dir, prefix) = if ends_with_sep || input.is_empty() {
        (resolved.clone(), String::new())
    } else {
        let parent = resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolved.clone());
        let pref = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        (parent, pref)
    };

    let target_kind = match std::fs::metadata(&resolved) {
        Ok(m) if m.is_dir() => "directory",
        Ok(_) => "file",
        Err(_) => "missing",
    };

    let dir_str = dir.to_string_lossy().into_owned();
    let resolved_str = resolved.to_string_lossy().into_owned();

    let listing = match resolve_absolute_path(
        &dir_str,
        &state.config.file_root,
        &state.config.kiro_desk_data_dir,
        RequireKind::Directory,
    ) {
        Ok(r) => r,
        Err(f) if f.status == 403 => return confine_error(f),
        Err(_) => {
            return (
                StatusCode::OK,
                Json(DirListing {
                    dir: dir_str,
                    entries: Vec::new(),
                    target: resolved_str,
                    target_kind,
                }),
            )
                .into_response();
        }
    };

    let roots = absolute_roots(&state.config.file_root, &state.config.kiro_desk_data_dir);
    let prefix_lower = prefix.to_lowercase();
    let mut names = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&listing.real) {
        for item in rd.flatten() {
            let Ok(ft) = item.file_type() else {
                continue;
            };
            let os_name = item.file_name();
            if let Some(target) = classify_dirent(&listing.real, &os_name, &ft, &roots)
                && target.kind == DirentKind::Directory
            {
                let name = os_name.to_string_lossy().into_owned();
                if name.to_lowercase().starts_with(&prefix_lower) {
                    names.push(name);
                }
            }
        }
    }

    names.sort_by(|a, b| {
        let a_dot = a.starts_with('.');
        let b_dot = b.starts_with('.');
        if a_dot != b_dot {
            if a_dot {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            }
        } else {
            a.cmp(b)
        }
    });
    names.truncate(500);

    let entries: Vec<String> = names
        .into_iter()
        .map(|name| dir.join(name).to_string_lossy().into_owned())
        .collect();

    (
        StatusCode::OK,
        Json(DirListing {
            dir: dir_str,
            entries,
            target: resolved_str,
            target_kind,
        }),
    )
        .into_response()
}

pub async fn get_fs_file(
    State(state): State<Arc<AppState>>,
    Query(query): Query<FsFileQuery>,
    headers: HeaderMap,
) -> Response {
    let file_path = query.path.as_deref().unwrap_or("").trim();
    if file_path.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "path parameter is required");
    }
    if !Path::new(file_path).is_absolute() {
        return json_error(StatusCode::BAD_REQUEST, "path must be absolute");
    }

    let resolved = match resolve_absolute_path(
        file_path,
        &state.config.file_root,
        &state.config.kiro_desk_data_dir,
        RequireKind::File,
    ) {
        Ok(r) => r,
        Err(f) => return confine_error(f),
    };

    if query.download.as_deref() == Some("1") {
        let filename = resolved
            .real
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
            .replace('"', "");
        let file = match tokio::fs::File::open(&resolved.real).await {
            Ok(f) => f,
            Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
        };
        let stream = ReaderStream::new(file);
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(
                CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            )
            .header(CONTENT_LENGTH, resolved.metadata.len().to_string())
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    send_file_preview(
        &headers,
        query.raw.as_deref(),
        &resolved.real,
        &resolved.metadata,
    )
    .await
}
