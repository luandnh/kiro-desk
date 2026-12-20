//! Shared inline file preview helper matching `server/src/routes/filePreview.ts`.

use std::fmt::Write as _;
use std::fs::Metadata;
use std::path::Path;
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    ETAG, IF_NONE_MATCH, LAST_MODIFIED,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

use crate::routes::json_error;
use crate::util::filekind::{UploadKind, classify_kind, looks_binary, mime_for_ext};

/// Max bytes to hexdump for a binary preview.
const HEXDUMP_BYTES: usize = 4096;

/// Preview size caps: text/code at 1 MB, images/PDF at 20 MB.
const MAX_TEXT_PREVIEW_BYTES: u64 = 1024 * 1024;
const MAX_IMAGE_PREVIEW_BYTES: u64 = 20 * 1024 * 1024;

fn too_large_for_preview(size: u64, max_bytes: u64) -> Response {
    json_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!(
            "File too large for preview ({:.1} MB, max {} MB)",
            (size as f64) / (1024.0 * 1024.0),
            max_bytes / (1024 * 1024)
        ),
    )
}

fn hexdump(buf: &[u8]) -> String {
    let mut lines = Vec::new();
    for (chunk_idx, slice) in buf.chunks(16).enumerate() {
        let off = chunk_idx * 16;
        let mut hex = Vec::with_capacity(17);
        let mut ascii = String::with_capacity(slice.len());
        for i in 0..16 {
            if let Some(&b) = slice.get(i) {
                let mut h = String::with_capacity(2);
                let _ = write!(&mut h, "{b:02x}");
                hex.push(h);
                ascii.push(if (0x20..=0x7e).contains(&b) {
                    b as char
                } else {
                    '.'
                });
            } else {
                hex.push("  ".to_string());
            }
            if i == 7 {
                hex.push(String::new());
            }
        }
        lines.push(format!("{off:08x}  {}  |{ascii}|", hex.join(" ")));
    }
    lines.join("\n")
}

async fn stream_file(
    real_target: &Path,
    size: u64,
    content_type: &str,
    extra_headers: Vec<(axum::http::HeaderName, String)>,
) -> Response {
    let file = match tokio::fs::File::open(real_target).await {
        Ok(f) => f,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
    };
    let stream = ReaderStream::new(file);
    let mut builder = Response::builder().status(StatusCode::OK);
    builder = builder
        .header(CONTENT_TYPE, content_type)
        .header(CONTENT_LENGTH, size.to_string());
    for (k, v) in extra_headers {
        builder = builder.header(k, v);
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Serves one already-resolved file for inline preview. Confinement is the caller's job.
pub async fn send_file_preview(
    headers: &HeaderMap,
    raw_query: Option<&str>,
    real_target: &Path,
    metadata: &Metadata,
) -> Response {
    let size = metadata.len();
    let ext = real_target
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default();
    let mime = mime_for_ext(&ext);
    let is_image = mime.starts_with("image/");
    let is_pdf = mime == "application/pdf";
    let is_html = mime == "text/html" && raw_query == Some("1");
    let kind = classify_kind(&real_target.to_string_lossy());

    if is_image || is_pdf {
        if size > MAX_IMAGE_PREVIEW_BYTES {
            return too_large_for_preview(size, MAX_IMAGE_PREVIEW_BYTES);
        }
    } else if kind != UploadKind::Binary && size > MAX_TEXT_PREVIEW_BYTES {
        return too_large_for_preview(size, MAX_TEXT_PREVIEW_BYTES);
    }

    if is_html {
        if size > MAX_TEXT_PREVIEW_BYTES {
            return too_large_for_preview(size, MAX_TEXT_PREVIEW_BYTES);
        }
        return stream_file(
            real_target,
            size,
            "text/html; charset=utf-8",
            vec![
                (
                    CONTENT_SECURITY_POLICY,
                    "sandbox allow-scripts allow-forms".to_string(),
                ),
                (CACHE_CONTROL, "no-store".to_string()),
            ],
        )
        .await;
    }

    if is_image || is_pdf {
        let mtime = metadata.modified().unwrap_or(UNIX_EPOCH);
        let mtime_ms = mtime
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let etag = format!("W/\"{size}-{mtime_ms}\"");
        let last_mod: DateTime<Utc> = mtime.into();
        let last_mod_str = last_mod.format("%a, %d %b %Y %H:%M:%S GMT").to_string();

        if headers
            .get(IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == etag)
        {
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(v) = HeaderValue::from_str("private, no-cache") {
                resp.headers_mut().insert(CACHE_CONTROL, v);
            }
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(ETAG, v);
            }
            if let Ok(v) = HeaderValue::from_str(&last_mod_str) {
                resp.headers_mut().insert(LAST_MODIFIED, v);
            }
            return resp;
        }

        return stream_file(
            real_target,
            size,
            mime,
            vec![
                (CACHE_CONTROL, "private, no-cache".to_string()),
                (ETAG, etag),
                (LAST_MODIFIED, last_mod_str),
                (CONTENT_DISPOSITION, "inline".to_string()),
            ],
        )
        .await;
    }

    if kind == UploadKind::Binary {
        let mut file = match tokio::fs::File::open(real_target).await {
            Ok(f) => f,
            Err(_) => return json_error(StatusCode::NOT_FOUND, "File not found"),
        };
        let to_read = (size as usize).min(HEXDUMP_BYTES);
        let mut buf = vec![0u8; to_read];
        let mut bytes_read = 0usize;
        while bytes_read < to_read {
            match file.read(&mut buf[bytes_read..]).await {
                Ok(0) => break,
                Ok(n) => bytes_read += n,
                Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Read failed"),
            }
        }
        let head = &buf[..bytes_read];

        if !looks_binary(head) {
            if size > MAX_TEXT_PREVIEW_BYTES {
                return too_large_for_preview(size, MAX_TEXT_PREVIEW_BYTES);
            }
            return stream_file(
                real_target,
                size,
                "text/plain; charset=utf-8",
                vec![(CONTENT_DISPOSITION, "inline".to_string())],
            )
            .await;
        }

        let dump = hexdump(head);
        let mut body = format!(
            "Binary file - {size} bytes\nShowing first {bytes_read} bytes as hexdump:\n\n{dump}"
        );
        if size > bytes_read as u64 {
            body.push_str("\n\n… (truncated)");
        }
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(CONTENT_DISPOSITION, "inline")
            .body(Body::from(body))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    stream_file(
        real_target,
        size,
        "text/plain; charset=utf-8",
        vec![(CONTENT_DISPOSITION, "inline".to_string())],
    )
    .await
}
