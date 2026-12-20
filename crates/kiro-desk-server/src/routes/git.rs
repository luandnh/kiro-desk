//! Git status, diff, stage, unstage, discard, and commit routes,
//! matching `server/src/routes/git.ts`.
//!
//! Invokes `git` directly via `tokio::process::Command` with `--literal-pathspecs` and `--`,
//! never through a shell, confined to chat cwd + `fileRoot`, with a 512 KB diff cap.

use std::path::{Path as StdPath, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kiro_desk_core::confined_file::{
    ConfineFailure, RequireKind, confine_to_root, real_confine_ancestor, resolve_chat_path,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::routes::{confine_error, json_error, ok_json, parse_json_value};
use crate::state::AppState;

const MAX_BUFFER: usize = 4 * 1024 * 1024;
const MAX_DIFF_BYTES: usize = 512 * 1024;

#[derive(Debug, Default, Deserialize)]
pub struct GitDiffQuery {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    staged: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileStatus {
    pub path: String,
    pub index: String,
    pub worktree: String,
    pub staged: bool,
    pub untracked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusResponse {
    pub is_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub files: Vec<GitFileStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiffResponse {
    pub path: String,
    pub staged: bool,
    pub diff: String,
}

struct GitResult {
    ok: bool,
    stdout: String,
    stderr: String,
    missing: bool,
}

async fn run_git(cwd: &StdPath, args: &[&str]) -> GitResult {
    let mut cmd = Command::new("git");
    cmd.arg("--literal-pathspecs")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return GitResult {
                ok: false,
                stdout: String::new(),
                stderr: err.to_string(),
                missing: err.kind() == std::io::ErrorKind::NotFound,
            };
        }
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let read_capped = |pipe: Option<tokio::process::ChildStdout>| async move {
        let mut buf = Vec::new();
        let Some(mut r) = pipe else {
            return (buf, false);
        };
        let mut chunk = [0u8; 8192];
        loop {
            match r.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_BUFFER.saturating_sub(buf.len());
                    if remaining == 0 {
                        return (buf, true);
                    }
                    let take = n.min(remaining);
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        return (buf, true);
                    }
                }
                Err(_) => break,
            }
        }
        (buf, false)
    };

    let read_err = |pipe: Option<tokio::process::ChildStderr>| async move {
        let mut buf = Vec::new();
        if let Some(r) = pipe {
            let mut limited = r.take(64 * 1024);
            let _ = limited.read_to_end(&mut buf).await;
        }
        buf
    };

    let ((stdout_bytes, overflowed), stderr_bytes) =
        tokio::join!(read_capped(stdout_pipe), read_err(stderr_pipe));

    if overflowed {
        let _ = child.kill().await;
    }
    let status = child.wait().await;
    let ok = !overflowed && status.map(|s| s.success()).unwrap_or(false);

    GitResult {
        ok,
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        missing: false,
    }
}

async fn chat_cwd(state: &AppState, chat_id: &str) -> Result<PathBuf, ConfineFailure> {
    let cwd = state
        .manager
        .get_chat_cwd(chat_id)
        .await
        .map_err(|_| ConfineFailure::new(404, "Chat not found"))?;
    let resolved = resolve_chat_path(
        &cwd,
        &state.config.file_root,
        Some(""),
        RequireKind::Directory,
    )?;
    Ok(resolved.cwd)
}

fn confine_paths(
    cwd: &StdPath,
    file_root: &StdPath,
    input: Option<&Vec<Value>>,
) -> Result<Vec<String>, ConfineFailure> {
    let Some(arr) = input else {
        return Err(ConfineFailure::new(400, "paths must be a non-empty list"));
    };
    if arr.is_empty() || arr.len() > 1000 {
        return Err(ConfineFailure::new(400, "paths must be a non-empty list"));
    }

    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(p) = item.as_str() else {
            return Err(ConfineFailure::new(400, "Invalid path"));
        };
        if p.is_empty() || p.contains('\0') {
            return Err(ConfineFailure::new(400, "Invalid path"));
        }
        let Some(abs) = confine_to_root(cwd, p) else {
            return Err(ConfineFailure::new(400, "Invalid path"));
        };
        if abs == kiro_desk_core::paths::lexical_resolve_cwd(cwd) {
            return Err(ConfineFailure::new(400, "Invalid path"));
        }
        if !real_confine_ancestor(file_root, &abs) {
            return Err(ConfineFailure::new(403, "Path outside allowed root"));
        }
        let rel = abs
            .strip_prefix(kiro_desk_core::paths::lexical_resolve_cwd(cwd))
            .map_err(|_| ConfineFailure::new(400, "Invalid path"))?;
        out.push(rel.to_string_lossy().replace('\\', "/"));
    }
    Ok(out)
}

fn fail_git(r: &GitResult) -> Response {
    if r.missing {
        json_error(StatusCode::INTERNAL_SERVER_ERROR, "git is not installed")
    } else {
        let msg = r.stderr.trim();
        json_error(
            StatusCode::BAD_REQUEST,
            if msg.is_empty() { "git failed" } else { msg },
        )
    }
}

fn parse_status<F>(raw: &str, root_to_cwd: F) -> (Option<String>, Vec<GitFileStatus>)
where
    F: Fn(&str) -> Option<String>,
{
    let parts: Vec<&str> = raw.split('\0').collect();
    let mut branch: Option<String> = None;
    let mut files = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let entry = parts[i];
        i += 1;
        if entry.is_empty() {
            continue;
        }
        if let Some(rest) = entry.strip_prefix("## ") {
            let head = rest
                .strip_prefix("No commits yet on ")
                .or_else(|| rest.strip_prefix("Initial commit on "))
                .unwrap_or(rest);
            let b = head
                .split("...")
                .next()
                .unwrap_or("")
                .split(' ')
                .next()
                .unwrap_or("");
            if !b.is_empty() {
                branch = Some(b.to_string());
            }
            continue;
        }
        if entry.len() < 4 {
            continue;
        }
        let bytes = entry.as_bytes();
        let index_ch = bytes[0] as char;
        let worktree_ch = bytes[1] as char;
        let file = &entry[3..];
        if index_ch == 'R' || index_ch == 'C' {
            // Skip rename/copy old path.
            i += 1;
        }
        let Some(rel) = root_to_cwd(file) else {
            continue;
        };
        let untracked = index_ch == '?';
        files.push(GitFileStatus {
            path: rel,
            index: if untracked {
                " ".to_string()
            } else {
                index_ch.to_string()
            },
            worktree: if untracked {
                "?".to_string()
            } else {
                worktree_ch.to_string()
            },
            staged: !untracked && index_ch != ' ',
            untracked,
        });
    }
    (branch, files)
}

async fn repo_status(cwd: &StdPath) -> GitStatusResponse {
    let top = run_git(cwd, &["rev-parse", "--show-toplevel"]).await;
    if !top.ok {
        return GitStatusResponse {
            is_repo: false,
            branch: None,
            files: Vec::new(),
        };
    }
    let root_raw = PathBuf::from(top.stdout.trim());
    let root = std::fs::canonicalize(&root_raw).unwrap_or(root_raw);
    let real_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());

    let st = run_git(cwd, &["status", "--porcelain=v1", "-z", "-b", "-uall"]).await;
    if !st.ok {
        return GitStatusResponse {
            is_repo: false,
            branch: None,
            files: Vec::new(),
        };
    }

    let (branch, files) = parse_status(&st.stdout, |p| {
        let joined = root.join(p);
        let rel = joined.strip_prefix(&real_cwd).ok()?;
        let s = rel.to_string_lossy().replace('\\', "/");
        if s.starts_with("..") { None } else { Some(s) }
    });

    GitStatusResponse {
        is_repo: true,
        branch,
        files,
    }
}

fn cap_diff(text: &str) -> String {
    if text.len() <= MAX_DIFF_BYTES {
        return text.to_string();
    }
    // Truncate cleanly on a UTF-8 char boundary.
    let mut end = MAX_DIFF_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n\\ diff truncated at {} KB\n",
        &text[..end],
        MAX_DIFF_BYTES / 1024
    )
}

fn synthetic_add_diff(rel: &str, text: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let head =
        format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n");
    if lines.is_empty() {
        return head;
    }
    let body: String = lines
        .iter()
        .map(|l| format!("+{l}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{head}@@ -0,0 +1,{} @@\n{body}\n", lines.len())
}

async fn has_head(cwd: &StdPath) -> bool {
    run_git(cwd, &["rev-parse", "--verify", "-q", "HEAD"])
        .await
        .ok
}

pub async fn git_status(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let cwd = match chat_cwd(&state, &id).await {
        Ok(c) => c,
        Err(f) => return confine_error(f),
    };
    (StatusCode::OK, Json(repo_status(&cwd).await)).into_response()
}

pub async fn git_diff(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<GitDiffQuery>,
) -> Response {
    let cwd = match chat_cwd(&state, &id).await {
        Ok(c) => c,
        Err(f) => return confine_error(f),
    };
    let path_val = vec![query.path.map(Value::String).unwrap_or(Value::Null)];
    let paths = match confine_paths(&cwd, &state.config.file_root, Some(&path_val)) {
        Ok(p) => p,
        Err(f) => return confine_error(f),
    };
    let rel = paths[0].clone();
    let staged = query.staged.as_deref() == Some("1");

    let status = repo_status(&cwd).await;
    if !status.is_repo {
        return json_error(StatusCode::BAD_REQUEST, "Not a git repository");
    }

    if !staged && status.files.iter().any(|f| f.untracked && f.path == rel) {
        let Ok(text) = tokio::fs::read_to_string(cwd.join(&rel)).await else {
            return json_error(StatusCode::NOT_FOUND, "File not found");
        };
        return (
            StatusCode::OK,
            Json(GitDiffResponse {
                path: rel.clone(),
                staged,
                diff: cap_diff(&synthetic_add_diff(&rel, &text)),
            }),
        )
            .into_response();
    }

    let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
    if staged {
        args.push("--cached");
    }
    args.push("--");
    args.push(&rel);
    let r = run_git(&cwd, &args).await;
    if !r.ok && r.stdout.is_empty() {
        return fail_git(&r);
    }
    (
        StatusCode::OK,
        Json(GitDiffResponse {
            path: rel,
            staged,
            diff: cap_diff(&r.stdout),
        }),
    )
        .into_response()
}

async fn run_paths_action<F, Fut>(
    state: Arc<AppState>,
    chat_id: String,
    body: Bytes,
    act: F,
) -> Response
where
    F: FnOnce(PathBuf, Vec<String>, GitStatusResponse) -> Fut,
    Fut: std::future::Future<Output = GitResult>,
{
    let cwd = match chat_cwd(&state, &chat_id).await {
        Ok(c) => c,
        Err(f) => return confine_error(f),
    };
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let paths_arr = val.get("paths").and_then(Value::as_array);
    let paths = match confine_paths(&cwd, &state.config.file_root, paths_arr) {
        Ok(p) => p,
        Err(f) => return confine_error(f),
    };
    let status = repo_status(&cwd).await;
    if !status.is_repo {
        return json_error(StatusCode::BAD_REQUEST, "Not a git repository");
    }
    let r = act(cwd, paths, status).await;
    if r.ok { ok_json() } else { fail_git(&r) }
}

pub async fn git_stage(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    run_paths_action(state, id, body, |cwd, paths, _status| async move {
        let mut args: Vec<&str> = vec!["add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        run_git(&cwd, &args).await
    })
    .await
}

pub async fn git_unstage(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    run_paths_action(state, id, body, |cwd, paths, _status| async move {
        if has_head(&cwd).await {
            let mut args: Vec<&str> = vec!["restore", "--staged", "--"];
            args.extend(paths.iter().map(String::as_str));
            run_git(&cwd, &args).await
        } else {
            let mut args: Vec<&str> = vec!["rm", "-r", "-q", "--cached", "--"];
            args.extend(paths.iter().map(String::as_str));
            run_git(&cwd, &args).await
        }
    })
    .await
}

pub async fn git_discard(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    run_paths_action(state, id, body, |cwd, paths, status| async move {
        let is_untracked = |p: &str| {
            let prefix = format!("{p}/");
            status
                .files
                .iter()
                .any(|f| f.untracked && (f.path == p || f.path.starts_with(&prefix)))
        };
        let untracked: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|p| is_untracked(p))
            .collect();
        let tracked: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|p| !is_untracked(p))
            .collect();

        if !untracked.is_empty() {
            let mut args: Vec<&str> = vec!["clean", "-f", "-d", "-q", "--"];
            args.extend(untracked);
            let r = run_git(&cwd, &args).await;
            if !r.ok {
                return r;
            }
        }
        if tracked.is_empty() {
            return GitResult {
                ok: true,
                stdout: String::new(),
                stderr: String::new(),
                missing: false,
            };
        }
        if has_head(&cwd).await {
            let mut args: Vec<&str> =
                vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"];
            args.extend(tracked);
            run_git(&cwd, &args).await
        } else {
            let mut args: Vec<&str> = vec!["rm", "-r", "-f", "-q", "--cached", "--"];
            args.extend(tracked);
            run_git(&cwd, &args).await
        }
    })
    .await
}

pub async fn git_commit(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let cwd = match chat_cwd(&state, &id).await {
        Ok(c) => c,
        Err(f) => return confine_error(f),
    };
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let message = val
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if message.is_empty() || message.contains('\0') {
        return json_error(StatusCode::BAD_REQUEST, "message is required");
    }
    let r = run_git(&cwd, &["commit", "-m", message]).await;
    if r.ok { ok_json() } else { fail_git(&r) }
}
