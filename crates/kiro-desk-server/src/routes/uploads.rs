//! Multipart file upload route with size caps and binary triage,
//! matching `server/src/routes/uploads.ts`.

use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use kiro_desk_core::confined_file::confine_to_root;
use kiro_desk_core::paths::is_valid_chat_id;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::routes::json_error;
use crate::state::AppState;
use crate::util::filekind::{UploadKind, classify_kind, mime_for_ext};

const MAX_FILES_PER_REQUEST: usize = 20;
const STRINGS_SCAN_BYTES: usize = 256 * 1024;
const SAMPLE_STRINGS_LIMIT: usize = 40;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadTriage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strings: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadedFile {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub mime_type: String,
    pub kind: UploadKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triage: Option<UploadTriage>,
}

#[derive(Debug, Serialize)]
pub struct UploadResponse {
    pub files: Vec<UploadedFile>,
}

fn sanitize_name(raw: &str) -> String {
    let base = StdPath::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return format!("upload-{}", Utc::now().timestamp_millis());
    }
    let no_dots = trimmed.trim_start_matches('.');
    if no_dots.is_empty() {
        format!("upload-{}", Utc::now().timestamp_millis())
    } else {
        no_dots.to_string()
    }
}

fn unique_path(dir: &StdPath, name: &str) -> PathBuf {
    let p = StdPath::new(name);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let stem = &name[..name.len() - ext.len()];

    let mut candidate = name.to_string();
    let mut n = 1usize;
    loop {
        let full = dir.join(&candidate);
        if !full.exists() {
            return full;
        }
        candidate = format!("{stem} ({n}){ext}");
        n += 1;
    }
}

async fn file_type_best_effort(abs_path: &StdPath) -> Option<String> {
    let fut = Command::new("file").arg("-b").arg(abs_path).output();
    let output = tokio::time::timeout(Duration::from_secs(5), fut)
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

async fn sample_strings(abs_path: &StdPath) -> Vec<String> {
    let Ok(mut file) = tokio::fs::File::open(abs_path).await else {
        return Vec::new();
    };
    let mut buf = vec![0u8; STRINGS_SCAN_BYTES];
    let mut read_total = 0usize;
    while read_total < STRINGS_SCAN_BYTES {
        match file.read(&mut buf[read_total..]).await {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(_) => break,
        }
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    for &b in &buf[..read_total] {
        if (0x20..=0x7e).contains(&b) {
            cur.push(b as char);
        } else {
            if cur.len() >= 6 {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            if out.len() >= SAMPLE_STRINGS_LIMIT {
                break;
            }
        }
    }
    if cur.len() >= 6 && out.len() < SAMPLE_STRINGS_LIMIT {
        out.push(cur);
    }
    out
}

pub async fn upload_files(
    State(state): State<Arc<AppState>>,
    Path(chat_id): Path<String>,
    mut multipart: Multipart,
) -> Response {
    if !is_valid_chat_id(Some(&chat_id)) {
        return json_error(StatusCode::BAD_REQUEST, "Invalid chat id");
    }

    let upload_dir = state.manager.chat_uploads_dir(&chat_id);
    if let Err(err) = std::fs::create_dir_all(&upload_dir) {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string());
    }
    #[cfg(unix)]
    {
        let _ = kiro_desk_core::paths::restrict_mode(&upload_dir, 0o700);
    }

    let max_bytes = state.config.max_upload_bytes;
    let mut results = Vec::new();

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(err) => return json_error(StatusCode::BAD_REQUEST, err.to_string()),
        };

        if results.len() >= MAX_FILES_PER_REQUEST {
            return json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("Too many files (max {MAX_FILES_PER_REQUEST})"),
            );
        }

        let raw_name = field.file_name().unwrap_or("upload");
        let name = sanitize_name(raw_name);
        if confine_to_root(&upload_dir, &name).is_none() {
            continue;
        }

        let dest = unique_path(&upload_dir, &name);
        let mut out_file = match tokio::fs::File::create(&dest).await {
            Ok(f) => f,
            Err(_) => {
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to store {name}"),
                );
            }
        };

        let mut total_bytes: u64 = 0;
        let mut hasher = Sha256::new();
        let mut field = field;
        let mut exceeded = false;

        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    total_bytes = total_bytes.saturating_add(chunk.len() as u64);
                    if total_bytes > max_bytes {
                        exceeded = true;
                        break;
                    }
                    hasher.update(&chunk);
                    if out_file.write_all(&chunk).await.is_err() {
                        let _ = tokio::fs::remove_file(&dest).await;
                        return json_error(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("Failed to store {name}"),
                        );
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    let _ = tokio::fs::remove_file(&dest).await;
                    return json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to store {name}"),
                    );
                }
            }
        }

        if exceeded {
            drop(out_file);
            let _ = tokio::fs::remove_file(&dest).await;
            let mb = (max_bytes as f64 / (1024.0 * 1024.0)).round() as u64;
            return json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("{name} exceeds the max upload size ({mb} MB)"),
            );
        }

        let _ = out_file.flush().await;
        drop(out_file);

        let dest_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&name)
            .to_string();
        let ext = dest
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let kind = classify_kind(&dest_name);

        let triage = if kind == UploadKind::Binary {
            let sha256 = hex::encode(hasher.finalize());
            let (ft, strings) = tokio::join!(file_type_best_effort(&dest), sample_strings(&dest));
            Some(UploadTriage {
                file_type: ft,
                sha256: Some(sha256),
                strings: if strings.is_empty() {
                    None
                } else {
                    Some(strings)
                },
            })
        } else {
            None
        };

        results.push(UploadedFile {
            name: dest_name,
            path: dest.to_string_lossy().into_owned(),
            size: total_bytes,
            mime_type: mime_for_ext(&ext).to_string(),
            kind,
            triage,
        });
    }

    (StatusCode::OK, Json(UploadResponse { files: results })).into_response()
}
