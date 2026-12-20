//! WebSocket streaming gateway matching `server/src/ws/gateway.ts`.
//!
//! Serves both `/ws?chatId=<id>&cursor=<seq>` (used by the web frontend) and
//! `/ws/chats/{id}?cursor=<seq>&after=<seq>` (REST-style alias).

pub mod dir_watchers;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::http::header::COOKIE;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use kiro_desk_core::db::{MessageAttachment, PermissionMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use crate::protocol::{KiroDeskEvent, PromptContentBlock};
use crate::state::AppState;
use crate::ws::dir_watchers::DirWatchers;

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
const WS_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsQuery {
    #[serde(default)]
    chat_id: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    after: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct WsChatQuery {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    after: Option<String>,
}

/// Outbound messages matching `ServerMessage` in `shared/src/ws-protocol.ts`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Event {
        event: KiroDeskEvent,
    },
    FsChanged {
        path: String,
    },
    ReplayComplete {
        head: u64,
    },
    Resync {
        reason: String,
    },
    Ack {
        action: String,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Pong,
    Error {
        message: String,
    },
}

fn parse_cursor(cursor: Option<&str>, after: Option<&str>) -> u64 {
    cursor
        .or(after)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0)
}

fn cookie_header(headers: &HeaderMap) -> Option<&str> {
    headers.get(COOKIE).and_then(|v| v.to_str().ok())
}

/// `GET /ws?chatId=<id>&cursor=<seq>` (primary route matching `SessionSocket.ts`).
pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
) -> Response {
    let authorized = !state.auth_enabled() || state.has_valid_session(cookie_header(&headers));
    let chat_id = query.chat_id.filter(|s| !s.is_empty());
    let start_cursor = parse_cursor(query.cursor.as_deref(), query.after.as_deref());

    ws.max_message_size(WS_MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_socket(socket, state, authorized, chat_id, start_cursor))
}

/// `GET /ws/chats/{id}?cursor=<seq>&after=<seq>` (alias route).
pub async fn ws_chat_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<WsChatQuery>,
) -> Response {
    let authorized = !state.auth_enabled() || state.has_valid_session(cookie_header(&headers));
    let chat_id = if id.is_empty() { None } else { Some(id) };
    let start_cursor = parse_cursor(query.cursor.as_deref(), query.after.as_deref());

    ws.max_message_size(WS_MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_socket(socket, state, authorized, chat_id, start_cursor))
}

async fn send_msg(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: &ServerMessage,
) -> bool {
    let Ok(json) = serde_json::to_string(msg) else {
        return false;
    };
    sink.send(Message::Text(json.into())).await.is_ok()
}

async fn close_with_error(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    code: u16,
    reason: &'static str,
    error_message: impl Into<String>,
) {
    let _ = send_msg(
        sink,
        &ServerMessage::Error {
            message: error_message.into(),
        },
    )
    .await;
    let _ = sink
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
    let _ = sink.close().await;
}

async fn handle_socket(
    socket: WebSocket,
    state: Arc<AppState>,
    authorized: bool,
    chat_id: Option<String>,
    mut cursor: u64,
) {
    let (mut sink, mut stream) = socket.split();

    if !authorized {
        close_with_error(&mut sink, 1008, "Unauthorized", "Unauthorized").await;
        return;
    }

    let Some(chat_id) = chat_id else {
        close_with_error(&mut sink, 1008, "Missing chatId", "Missing chatId").await;
        return;
    };

    if let Err(err) = state.manager.ensure_open(&chat_id).await {
        close_with_error(&mut sink, 1011, "open failed", err.to_string()).await;
        return;
    }

    let Some(store) = state.manager.get_store(&chat_id) else {
        close_with_error(&mut sink, 1011, "no store", "Session store unavailable").await;
        return;
    };

    // Atomically subscribe before replaying so no live event is missed in the handoff.
    let (replay, mut live_rx) = store.subscribe_with_replay(cursor);
    if replay.gap {
        if !send_msg(
            &mut sink,
            &ServerMessage::Resync {
                reason: "cursor older than buffer; refetch full transcript".to_string(),
            },
        )
        .await
        {
            return;
        }
        cursor = store.head();
    } else {
        for event in replay.events {
            if event.seq <= cursor {
                continue;
            }
            cursor = event.seq;
            if !send_msg(&mut sink, &ServerMessage::Event { event }).await {
                return;
            }
        }
    }

    if !send_msg(
        &mut sink,
        &ServerMessage::ReplayComplete { head: store.head() },
    )
    .await
    {
        return;
    }

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ServerMessage>();
    let (fs_tx, mut fs_rx) = mpsc::unbounded_channel::<String>();
    let mut watchers = DirWatchers::new(fs_tx, Duration::from_millis(state.ws_debounce_ms));

    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.tick().await; // consume immediate first tick
    let mut alive = true;

    loop {
        tokio::select! {
            outbound = out_rx.recv() => {
                let Some(msg) = outbound else { break; };
                if !send_msg(&mut sink, &msg).await {
                    break;
                }
            }

            fs_path = fs_rx.recv() => {
                if let Some(path) = fs_path
                    && !send_msg(&mut sink, &ServerMessage::FsChanged { path }).await
                {
                    break;
                }
            }

            live = live_rx.recv() => {
                match live {
                    Ok(event) => {
                        if event.seq <= cursor {
                            continue;
                        }
                        cursor = event.seq;
                        if !send_msg(&mut sink, &ServerMessage::Event { event }).await {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        cursor = store.head();
                        if !send_msg(
                            &mut sink,
                            &ServerMessage::Resync {
                                reason: "event stream lagged; refetch full transcript".to_string(),
                            },
                        ).await {
                            break;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }

            _ = heartbeat.tick() => {
                if !alive {
                    let _ = sink.close().await;
                    break;
                }
                alive = false;
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }

            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        alive = true;
                        handle_client_text(
                            &text,
                            &state,
                            &chat_id,
                            &out_tx,
                            &mut watchers,
                        ).await;
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        alive = true;
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            handle_client_text(
                                text,
                                &state,
                                &chat_id,
                                &out_tx,
                                &mut watchers,
                            ).await;
                        } else {
                            let _ = out_tx.send(ServerMessage::Error {
                                message: "Invalid JSON".to_string(),
                            });
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        alive = true;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        alive = true;
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        break;
                    }
                }
            }
        }
    }

    watchers.close();
}

fn send_ack(out_tx: &mpsc::UnboundedSender<ServerMessage>, action: &str, res: Result<(), String>) {
    let msg = match res {
        Ok(()) => ServerMessage::Ack {
            action: action.to_string(),
            ok: true,
            error: None,
        },
        Err(err) => ServerMessage::Ack {
            action: action.to_string(),
            ok: false,
            error: Some(err),
        },
    };
    let _ = out_tx.send(msg);
}

async fn handle_client_text(
    raw: &str,
    state: &Arc<AppState>,
    chat_id: &str,
    out_tx: &mpsc::UnboundedSender<ServerMessage>,
    watchers: &mut DirWatchers,
) {
    let val: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => {
            let _ = out_tx.send(ServerMessage::Error {
                message: "Invalid JSON".to_string(),
            });
            return;
        }
    };

    let Some(msg_type) = val.get("type").and_then(Value::as_str) else {
        let _ = out_tx.send(ServerMessage::Error {
            message: "Unknown message type".to_string(),
        });
        return;
    };

    match msg_type {
        "ping" => {
            let _ = out_tx.send(ServerMessage::Pong);
        }

        "watch_paths" => {
            let paths: Vec<String> = val
                .get("paths")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if let Ok(cwd) = state.manager.get_chat_cwd(chat_id).await {
                watchers.sync(&paths, &cwd, &state.config.file_root);
            }
        }

        "prompt" => {
            let content: Vec<PromptContentBlock> = match val
                .get("content")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
            {
                Ok(Some(c)) => c,
                Ok(None) => Vec::new(),
                Err(e) => {
                    send_ack(out_tx, "prompt", Err(e.to_string()));
                    return;
                }
            };
            let attachments: Option<Vec<MessageAttachment>> = match val
                .get("attachments")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
            {
                Ok(a) => a,
                Err(e) => {
                    send_ack(out_tx, "prompt", Err(e.to_string()));
                    return;
                }
            };
            let retry = val.get("retry").and_then(Value::as_bool) == Some(true);

            let mgr = Arc::clone(&state.manager);
            let cid = chat_id.to_string();
            let tx = out_tx.clone();
            tokio::spawn(async move {
                let res = mgr
                    .run_prompt(&cid, content, attachments, retry)
                    .await
                    .map_err(|e| e.to_string());
                send_ack(&tx, "prompt", res);
            });
        }

        "steer" => {
            let text = val
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let client_id = val
                .get("clientId")
                .and_then(Value::as_str)
                .map(str::to_string);

            let mgr = Arc::clone(&state.manager);
            let cid = chat_id.to_string();
            let tx = out_tx.clone();
            tokio::spawn(async move {
                let res = mgr
                    .steer(&cid, &text, client_id)
                    .await
                    .map_err(|e| e.to_string());
                send_ack(&tx, "steer", res);
            });
        }

        "choice" | "choice_response" => {
            let tool_call_id = val.get("toolCallId").and_then(Value::as_str).unwrap_or("");
            let answer = val.get("answer").and_then(Value::as_str).unwrap_or("");
            let res = state
                .manager
                .answer_choice(chat_id, tool_call_id, answer)
                .map_err(|e| e.to_string());
            send_ack(out_tx, msg_type, res);
        }

        "permission" | "permission_response" => {
            let request_id = val.get("requestId").and_then(Value::as_str).unwrap_or("");
            let option_id = val
                .get("optionId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let cancelled = val.get("cancelled").and_then(Value::as_bool) == Some(true);
            let ok = state
                .manager
                .answer_permission(chat_id, request_id, option_id, cancelled);
            let res = if ok {
                Ok(())
            } else {
                Err("That permission request is no longer waiting".to_string())
            };
            send_ack(out_tx, msg_type, res);
        }

        "cancel" => {
            state.manager.cancel(chat_id);
            send_ack(out_tx, "cancel", Ok(()));
        }

        "set_mode" => {
            let mode_id = val
                .get("modeId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mgr = Arc::clone(&state.manager);
            let cid = chat_id.to_string();
            let tx = out_tx.clone();
            tokio::spawn(async move {
                let res = mgr
                    .set_mode(&cid, &mode_id)
                    .await
                    .map_err(|e| e.to_string());
                send_ack(&tx, "set_mode", res);
            });
        }

        "set_model" => {
            let model_id = val
                .get("modelId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mgr = Arc::clone(&state.manager);
            let cid = chat_id.to_string();
            let tx = out_tx.clone();
            tokio::spawn(async move {
                let res = mgr
                    .set_model(&cid, &model_id)
                    .await
                    .map_err(|e| e.to_string());
                send_ack(&tx, "set_model", res);
            });
        }

        "set_effort" => {
            let effort = val
                .get("effortLevel")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mgr = Arc::clone(&state.manager);
            let cid = chat_id.to_string();
            let tx = out_tx.clone();
            tokio::spawn(async move {
                let res = mgr
                    .set_effort(&cid, &effort)
                    .await
                    .map_err(|e| e.to_string());
                send_ack(&tx, "set_effort", res);
            });
        }

        "set_permission_mode" => {
            let mode_str = val.get("mode").and_then(Value::as_str);
            let res = match mode_str {
                Some("auto") => state
                    .manager
                    .set_permission_mode(chat_id, PermissionMode::Auto)
                    .map_err(|e| e.to_string()),
                Some("ask_shell") => state
                    .manager
                    .set_permission_mode(chat_id, PermissionMode::AskShell)
                    .map_err(|e| e.to_string()),
                Some("ask_all") => state
                    .manager
                    .set_permission_mode(chat_id, PermissionMode::AskAll)
                    .map_err(|e| e.to_string()),
                _ => Err("mode must be one of auto, ask_shell, ask_all".to_string()),
            };
            send_ack(out_tx, "set_permission_mode", res);
        }

        "exec_command" => {
            let command = val
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mgr = Arc::clone(&state.manager);
            let cid = chat_id.to_string();
            let tx = out_tx.clone();
            tokio::spawn(async move {
                let res = mgr
                    .exec_command(&cid, &command)
                    .await
                    .map_err(|e| e.to_string());
                send_ack(&tx, "exec_command", res);
            });
        }

        _ => {
            let _ = out_tx.send(ServerMessage::Error {
                message: "Unknown message type".to_string(),
            });
        }
    }
}
