//! Chat lifecycle, transcript, branching, rewind, revert, permission, choice,
//! and search routes matching `server/src/routes/chats.ts`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kiro_desk_core::db::{MessageAttachment, PermissionMode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::protocol::PromptContentBlock;
use crate::routes::{
    json_error, ok_json, parse_json_value, parse_optional_json, session_error,
    session_error_with_status,
};
use crate::session::CreateChatOptions;
use crate::state::AppState;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TranscriptQuery {
    #[serde(default)]
    offset: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct PromptBody {
    #[serde(default)]
    prompt: Vec<PromptContentBlock>,
    #[serde(default)]
    attachments: Option<Vec<MessageAttachment>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetModelBody {
    #[serde(default)]
    model_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetEffortBody {
    #[serde(default)]
    effort_level: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetModeBody {
    #[serde(default)]
    mode_id: String,
}

#[derive(Debug, Default, Deserialize)]
struct RenameBody {
    #[serde(default)]
    title: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CutChatBody {
    #[serde(default)]
    message_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionBody {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    option_id: Option<String>,
    #[serde(default)]
    cancelled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChoiceBody {
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    answer: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SetCwdBody {
    #[serde(default)]
    cwd: Option<String>,
}

pub async fn list_chats(State(state): State<Arc<AppState>>) -> Response {
    match state.manager.list_chats().await {
        Ok(chats) => (StatusCode::OK, Json(json!({ "chats": chats }))).into_response(),
        Err(err) => session_error(err),
    }
}

pub async fn create_chat(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(obj) = val.as_object() else {
        return json_error(StatusCode::BAD_REQUEST, "Expected JSON object");
    };

    if let Some(pid) = obj.get("projectId")
        && !pid.is_null()
        && !pid.is_string()
    {
        return json_error(StatusCode::BAD_REQUEST, "projectId must be a string");
    }

    let str_opt = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_string);
    let opts = CreateChatOptions {
        cwd: str_opt("cwd"),
        project_id: str_opt("projectId"),
        agent_id: str_opt("agentId"),
        model_id: str_opt("modelId"),
        effort_level: str_opt("effortLevel"),
        fresh_workspace: obj
            .get("freshWorkspace")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        chat_id: str_opt("chatId"),
        ephemeral: obj.get("ephemeral").and_then(Value::as_bool) == Some(true),
    };

    match state.manager.create_chat(opts).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error(err),
    }
}

pub async fn search_chats(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SearchQuery>,
) -> Response {
    let q = query.q.as_deref().unwrap_or("").trim();
    if q.is_empty() {
        return (StatusCode::OK, Json(json!({ "hits": [] }))).into_response();
    }
    let project_id = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let limit = query
        .limit
        .as_deref()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0);

    match state.manager.search_transcripts(q, project_id, limit).await {
        Ok(hits) => (StatusCode::OK, Json(json!({ "hits": hits }))).into_response(),
        Err(err) => session_error(err),
    }
}

pub async fn get_chat(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.manager.get_detail(&id).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error_with_status(StatusCode::NOT_FOUND, err),
    }
}

pub async fn get_transcript_page(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<TranscriptQuery>,
) -> Response {
    let offset = query
        .offset
        .as_deref()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&v| v >= 0);
    let limit = query
        .limit
        .as_deref()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&v| v > 0);
    let (Some(offset), Some(limit)) = (offset, limit) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "offset (>=0) and limit (>0) are required",
        );
    };

    match state
        .manager
        .get_transcript_page(&id, offset as usize, limit as usize)
    {
        Ok(items) => (StatusCode::OK, Json(json!({ "items": items }))).into_response(),
        Err(err) => session_error_with_status(StatusCode::NOT_FOUND, err),
    }
}

pub async fn run_prompt(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: PromptBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state
        .manager
        .run_prompt(&id, req.prompt, req.attachments, false)
        .await
    {
        Ok(()) => ok_json(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn cancel_chat(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    state.manager.cancel(&id);
    ok_json()
}

pub async fn set_model(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: SetModelBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state.manager.set_model(&id, &req.model_id).await {
        Ok(()) => ok_json(),
        Err(err) => session_error(err),
    }
}

pub async fn set_effort(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: SetEffortBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state.manager.set_effort(&id, &req.effort_level).await {
        Ok(()) => ok_json(),
        Err(err) => session_error(err),
    }
}

pub async fn set_mode(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: SetModeBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state.manager.set_mode(&id, &req.mode_id).await {
        Ok(()) => ok_json(),
        Err(err) => session_error(err),
    }
}

pub async fn get_usage(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.manager.get_usage(&id).await {
        Ok(usage) => (StatusCode::OK, Json(usage)).into_response(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn branch_chat(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: CutChatBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(message_id) = req.message_id.filter(|s| !s.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "messageId is required");
    };
    match state.manager.branch_chat(&id, &message_id).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn rewind_chat(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: CutChatBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(message_id) = req.message_id.filter(|s| !s.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "messageId is required");
    };
    match state.manager.rewind_chat(&id, &message_id).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn revert_checkpoint(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: CutChatBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(message_id) = req.message_id.filter(|s| !s.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "messageId is required");
    };
    match state.manager.revert_to_checkpoint(&id, &message_id).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn answer_permission(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: PermissionBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(request_id) = req.request_id.filter(|s| !s.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "requestId is required");
    };
    let cancelled = req.cancelled == Some(true);
    let option_id = req.option_id.filter(|s| !s.is_empty());
    if !cancelled && option_id.is_none() {
        return json_error(StatusCode::BAD_REQUEST, "optionId or cancelled is required");
    }

    match state.db.get_chat(&id) {
        Ok(None) => return json_error(StatusCode::NOT_FOUND, format!("Unknown chat: {id}")),
        Err(err) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
        Ok(Some(_)) => {}
    }

    let ok = state
        .manager
        .answer_permission(&id, &request_id, option_id, cancelled);
    if !ok {
        return json_error(
            StatusCode::CONFLICT,
            "That permission request is no longer waiting",
        );
    }
    ok_json()
}

pub async fn answer_choice(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: ChoiceBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let (Some(tool_call_id), Some(answer)) =
        (req.tool_call_id.filter(|s| !s.is_empty()), req.answer)
    else {
        return json_error(
            StatusCode::BAD_REQUEST,
            "toolCallId and answer are required",
        );
    };

    match state.manager.answer_choice(&id, &tool_call_id, &answer) {
        Ok(()) => ok_json(),
        Err(err) => session_error_with_status(StatusCode::CONFLICT, err),
    }
}

pub async fn set_permission_mode(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let mode_str = val.get("mode").and_then(Value::as_str);
    let mode = match mode_str {
        Some("auto") => PermissionMode::Auto,
        Some("ask_shell") => PermissionMode::AskShell,
        Some("ask_all") => PermissionMode::AskAll,
        _ => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "mode must be one of auto, ask_shell, ask_all",
            );
        }
    };

    match state.manager.set_permission_mode(&id, mode) {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "mode": mode.as_str() })),
        )
            .into_response(),
        Err(err) => session_error_with_status(StatusCode::NOT_FOUND, err),
    }
}

pub async fn rename_chat(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: RenameBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    match state.manager.rename_chat(&id, &req.title) {
        Ok(()) => ok_json(),
        Err(err) => session_error(err),
    }
}

pub async fn pin_chat(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let val = match parse_json_value(&body) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(pinned) = val.get("pinned").and_then(Value::as_bool) else {
        return json_error(StatusCode::BAD_REQUEST, "pinned must be true or false");
    };
    match state.manager.pin_chat(&id, pinned) {
        Ok(()) => ok_json(),
        Err(err) => session_error_with_status(StatusCode::NOT_FOUND, err),
    }
}

pub async fn set_chat_cwd(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let req: SetCwdBody = match parse_optional_json(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let cwd = req.cwd.as_deref().unwrap_or("").trim();
    if cwd.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "cwd is required");
    }
    match state.manager.set_chat_cwd(&id, cwd).await {
        Ok(resolved) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "cwd": resolved.to_string_lossy() })),
        )
            .into_response(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn reload_chat(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    state.kiro_cli.invalidate_agents().await;
    match state.manager.reload_chat(&id).await {
        Ok(detail) => (StatusCode::OK, Json(detail)).into_response(),
        Err(err) => session_error_with_status(StatusCode::BAD_REQUEST, err),
    }
}

pub async fn delete_chat(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.manager.delete_chat(&id).await {
        Ok(()) => ok_json(),
        Err(err) => session_error(err),
    }
}
