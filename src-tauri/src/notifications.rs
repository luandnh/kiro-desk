//! Native OS notifications and live tray status synchronization backed directly by
//! `SessionManager::subscribe_notifications()`.

use std::sync::Arc;

use kiro_desk_server::AppState;
use kiro_desk_server::session::ManagerNotification;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::broadcast::error::RecvError;

use crate::DesktopRuntime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotificationPayload {
    pub title: String,
    pub body: String,
    pub route: String,
}

fn chat_route(chat_id: &str) -> String {
    if chat_id.trim().is_empty() {
        "/activity".to_string()
    } else {
        format!("/c/{chat_id}")
    }
}

fn display_title(title: &str) -> &str {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        "Kiro Desk"
    } else {
        trimmed
    }
}

/// Maps a `ManagerNotification` into an OS notification payload when user attention is warranted.
pub fn notification_payload_for(notif: &ManagerNotification) -> Option<DesktopNotificationPayload> {
    match notif {
        ManagerNotification::PermissionWaiting { chat_id, title, .. } => {
            let label = display_title(title);
            Some(DesktopNotificationPayload {
                title: "Permission needed".to_string(),
                body: format!("{label} is waiting for your approval."),
                route: chat_route(chat_id),
            })
        }
        ManagerNotification::ChoiceWaiting { chat_id, title, .. } => {
            let label = display_title(title);
            Some(DesktopNotificationPayload {
                title: "Input needed".to_string(),
                body: format!("{label} is waiting for your choice."),
                route: chat_route(chat_id),
            })
        }
        ManagerNotification::TurnCompleted { chat_id, title, .. } => {
            let label = display_title(title);
            Some(DesktopNotificationPayload {
                title: "Turn completed".to_string(),
                body: format!("{label} finished."),
                route: chat_route(chat_id),
            })
        }
        ManagerNotification::TurnFailed {
            chat_id,
            title,
            message,
        } => {
            let label = display_title(title);
            let body = if message.trim().is_empty() {
                format!("{label} failed.")
            } else {
                format!("{label}: {}", message.trim())
            };
            Some(DesktopNotificationPayload {
                title: "Turn failed".to_string(),
                body,
                route: chat_route(chat_id),
            })
        }
        ManagerNotification::SessionStateChanged { .. } => None,
    }
}

fn should_notify(app: &AppHandle) -> bool {
    let Some(win) = app.get_webview_window("main") else {
        return true;
    };
    let visible = win.is_visible().unwrap_or(false);
    let focused = win.is_focused().unwrap_or(false);
    !visible || !focused
}

async fn sync_counts(app: &AppHandle, runtime: &DesktopRuntime, state: &AppState) {
    if let Ok(chats) = state.manager.list_chats().await {
        let running = chats.iter().filter(|c| c.running).count();
        let waiting = chats.iter().filter(|c| c.waiting_for.is_some()).count();
        runtime.update_counts(app, running, waiting).await;
    }
}

/// Spawns a background task subscribing to `SessionManager::subscribe_notifications()`,
/// keeping tray status updated and dispatching native OS notifications when hidden/unfocused.
pub fn spawn_notification_listener(
    app: AppHandle,
    runtime: Arc<DesktopRuntime>,
    state: Arc<AppState>,
) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        let mut rx = state.manager.subscribe_notifications();
        sync_counts(&app, &runtime, &state).await;

        loop {
            match rx.recv().await {
                Ok(notif) => {
                    sync_counts(&app, &runtime, &state).await;
                    if let Some(payload) = notification_payload_for(&notif)
                        && should_notify(&app)
                    {
                        runtime
                            .set_last_notification_route(payload.route.clone())
                            .await;
                        let _ = app
                            .notification()
                            .builder()
                            .title(&payload.title)
                            .body(&payload.body)
                            .show();
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    sync_counts(&app, &runtime, &state).await;
                }
                Err(RecvError::Closed) => break,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiro_desk_server::protocol::PendingPermission;

    #[test]
    fn maps_permission_choice_completed_failed_and_skips_state_changed() {
        let perm = ManagerNotification::PermissionWaiting {
            chat_id: "chat-1".to_string(),
            title: "Build API".to_string(),
            permission: PendingPermission {
                request_id: "req-1".to_string(),
                tool_call_id: None,
                title: "bash".to_string(),
                kind: None,
                options: vec![],
            },
        };
        assert_eq!(
            notification_payload_for(&perm),
            Some(DesktopNotificationPayload {
                title: "Permission needed".to_string(),
                body: "Build API is waiting for your approval.".to_string(),
                route: "/c/chat-1".to_string(),
            })
        );

        let choice = ManagerNotification::ChoiceWaiting {
            chat_id: "chat-2".to_string(),
            title: "   ".to_string(),
            tool_call_id: "tc-1".to_string(),
            choice_title: "Pick layout".to_string(),
        };
        assert_eq!(
            notification_payload_for(&choice),
            Some(DesktopNotificationPayload {
                title: "Input needed".to_string(),
                body: "Kiro Desk is waiting for your choice.".to_string(),
                route: "/c/chat-2".to_string(),
            })
        );

        let done = ManagerNotification::TurnCompleted {
            chat_id: "chat-3".to_string(),
            title: "Refactor".to_string(),
            stop_reason: "end_turn".to_string(),
        };
        assert_eq!(
            notification_payload_for(&done),
            Some(DesktopNotificationPayload {
                title: "Turn completed".to_string(),
                body: "Refactor finished.".to_string(),
                route: "/c/chat-3".to_string(),
            })
        );

        let failed = ManagerNotification::TurnFailed {
            chat_id: "".to_string(),
            title: "Deploy".to_string(),
            message: "exit 1".to_string(),
        };
        assert_eq!(
            notification_payload_for(&failed),
            Some(DesktopNotificationPayload {
                title: "Turn failed".to_string(),
                body: "Deploy: exit 1".to_string(),
                route: "/activity".to_string(),
            })
        );

        let state_changed = ManagerNotification::SessionStateChanged {
            chat_id: "chat-4".to_string(),
        };
        assert_eq!(notification_payload_for(&state_changed), None);
    }
}
