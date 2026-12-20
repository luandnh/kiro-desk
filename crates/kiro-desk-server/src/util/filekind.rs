//! File extension classification, MIME mapping, and binary content sniffing,
//! matching `server/src/util/filekind.ts`.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// How an uploaded file should be surfaced to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadKind {
    Image,
    Text,
    Binary,
}

impl UploadKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Text => "text",
            Self::Binary => "binary",
        }
    }
}

fn lowercase_ext(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default()
}

pub fn image_mime(ext_with_dot: &str) -> Option<&'static str> {
    match ext_with_dot {
        ".png" => Some("image/png"),
        ".jpg" | ".jpeg" => Some("image/jpeg"),
        ".gif" => Some("image/gif"),
        ".webp" => Some("image/webp"),
        ".svg" => Some("image/svg+xml"),
        ".bmp" => Some("image/bmp"),
        ".ico" => Some("image/x-icon"),
        ".avif" => Some("image/avif"),
        _ => None,
    }
}

pub fn is_text_ext(ext_with_dot: &str) -> bool {
    matches!(
        ext_with_dot,
        ".txt"
            | ".md"
            | ".markdown"
            | ".rst"
            | ".log"
            | ".csv"
            | ".tsv"
            | ".json"
            | ".jsonl"
            | ".yaml"
            | ".yml"
            | ".toml"
            | ".ini"
            | ".env"
            | ".cfg"
            | ".conf"
            | ".xml"
            | ".html"
            | ".htm"
            | ".css"
            | ".scss"
            | ".less"
            | ".js"
            | ".mjs"
            | ".cjs"
            | ".jsx"
            | ".ts"
            | ".tsx"
            | ".vue"
            | ".svelte"
            | ".py"
            | ".rb"
            | ".go"
            | ".rs"
            | ".java"
            | ".kt"
            | ".c"
            | ".h"
            | ".cpp"
            | ".hpp"
            | ".cc"
            | ".cs"
            | ".php"
            | ".swift"
            | ".scala"
            | ".sh"
            | ".bash"
            | ".zsh"
            | ".fish"
            | ".sql"
            | ".graphql"
            | ".proto"
            | ".dockerfile"
            | ".makefile"
            | ".gradle"
            | ".diff"
            | ".patch"
            | ".tex"
    )
}

/// Maps a file extension (with or without leading dot) to its MIME type.
pub fn mime_for_ext(ext: &str) -> &'static str {
    let lower = if ext.starts_with('.') {
        ext.to_ascii_lowercase()
    } else if ext.is_empty() {
        String::new()
    } else {
        format!(".{}", ext.to_ascii_lowercase())
    };
    if let Some(m) = image_mime(&lower) {
        return m;
    }
    match lower.as_str() {
        ".txt" | ".toml" => "text/plain",
        ".md" => "text/markdown",
        ".csv" => "text/csv",
        ".json" => "application/json",
        ".xml" => "application/xml",
        ".yaml" | ".yml" => "text/yaml",
        ".html" | ".htm" => "text/html",
        ".css" => "text/css",
        ".js" | ".mjs" => "application/javascript",
        ".ts" | ".tsx" => "text/typescript",
        ".pdf" => "application/pdf",
        ".zip" => "application/zip",
        ".tar" => "application/x-tar",
        ".gz" => "application/gzip",
        ".wasm" => "application/wasm",
        ".exe" | ".dll" => "application/vnd.microsoft.portable-executable",
        ".so" => "application/x-sharedlib",
        ".bin" => "application/octet-stream",
        _ => "application/octet-stream",
    }
}

/// Content-based binary sniff over a sampled head of a file.
pub fn looks_binary(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    if buf.len() >= 2 && ((buf[0] == 0xff && buf[1] == 0xfe) || (buf[0] == 0xfe && buf[1] == 0xff))
    {
        return true;
    }
    let mut control = 0usize;
    for &b in buf {
        if b == 0 {
            return true;
        }
        if b < 0x20 && !matches!(b, 9 | 10 | 12 | 13) {
            control += 1;
        }
    }
    (control as f64) / (buf.len() as f64) > 0.3
}

pub fn classify_kind(name: &str) -> UploadKind {
    let ext = lowercase_ext(name);
    if image_mime(&ext).is_some() {
        return UploadKind::Image;
    }
    if is_text_ext(&ext) {
        return UploadKind::Text;
    }
    UploadKind::Binary
}
