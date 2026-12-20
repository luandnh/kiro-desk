//! Axum HTTP + WebSocket router builder matching `server/src/app.ts`.

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{delete, get, patch, post, put};

use crate::routes::{
    agents, analytics, auth, chats, external, fs, git, health, models, projects, push, settings,
    static_files, subagents, uploads, workspace,
};
use crate::state::AppState;
use crate::ws;

/// Builds the complete Kiro Desk Axum [`Router`] (REST API, WebSocket gateway,
/// auth middleware, and static SPA fallback) bound to `state`.
///
/// Embeddable in-process by both `kiro-desk-cli` and the Tauri desktop shell.
pub fn build_router(state: Arc<AppState>) -> Router {
    let upload_route = Router::new()
        .route("/api/chats/{chatId}/uploads", post(uploads::upload_files))
        .layer(DefaultBodyLimit::disable());

    Router::new()
        // Health & Auth
        .route("/api/health", get(health::health))
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .route("/api/logout-all", post(auth::logout_all))
        .route("/api/devices", get(auth::list_devices))
        .route("/api/devices/{id}", delete(auth::revoke_device))
        // Models, Agents, Settings, Tools, Analytics
        .route("/api/models", get(models::list_models))
        .route("/api/agents", get(agents::list_agents))
        .route("/api/settings", get(settings::get_settings))
        .route("/api/settings/defaults", put(settings::update_defaults))
        .route("/api/tools", get(settings::get_tools))
        .route("/api/tools/mcp", post(settings::add_mcp_server))
        .route(
            "/api/tools/mcp/{name}",
            put(settings::set_mcp_server_disabled).delete(settings::remove_mcp_server),
        )
        .route("/api/analytics/usage", get(analytics::usage_analytics))
        // Filesystem routes
        .route("/api/fs/dirs", get(fs::list_dirs))
        .route("/api/fs/file", get(fs::get_fs_file))
        // Chats
        .route(
            "/api/chats",
            get(chats::list_chats).post(chats::create_chat),
        )
        .route("/api/chats/search", get(chats::search_chats))
        .route(
            "/api/chats/{id}",
            get(chats::get_chat).delete(chats::delete_chat),
        )
        .route(
            "/api/chats/{id}/transcript",
            get(chats::get_transcript_page),
        )
        .route("/api/chats/{id}/prompt", post(chats::run_prompt))
        .route("/api/chats/{id}/cancel", post(chats::cancel_chat))
        .route("/api/chats/{id}/model", post(chats::set_model))
        .route("/api/chats/{id}/effort", post(chats::set_effort))
        .route("/api/chats/{id}/mode", post(chats::set_mode))
        .route("/api/chats/{id}/usage", get(chats::get_usage))
        .route("/api/chats/{id}/branch", post(chats::branch_chat))
        .route("/api/chats/{id}/rewind", post(chats::rewind_chat))
        .route("/api/chats/{id}/revert", post(chats::revert_checkpoint))
        .route("/api/chats/{id}/permission", post(chats::answer_permission))
        .route("/api/chats/{id}/choice", post(chats::answer_choice))
        .route(
            "/api/chats/{id}/permission-mode",
            post(chats::set_permission_mode),
        )
        .route("/api/chats/{id}/rename", post(chats::rename_chat))
        .route("/api/chats/{id}/pin", post(chats::pin_chat))
        .route("/api/chats/{id}/cwd", post(chats::set_chat_cwd))
        .route("/api/chats/{id}/reload", post(chats::reload_chat))
        // Subagents
        .route("/api/chats/{id}/subagents", get(subagents::list_subagents))
        .route(
            "/api/chats/{id}/subagents/{subagentId}",
            get(subagents::get_subagent_detail),
        )
        .route(
            "/api/chats/{id}/subagents/{subagentId}/transcript",
            get(subagents::get_subagent_detail),
        )
        // Workspace & Git
        .route("/api/chats/{id}/tree", get(workspace::get_tree))
        .route(
            "/api/chats/{id}/files",
            get(workspace::list_workspace_files),
        )
        .route("/api/chats/{id}/download", get(workspace::download_file))
        .route("/api/chats/{id}/preview", get(workspace::preview_file))
        .route("/api/chats/{id}/git/status", get(git::git_status))
        .route("/api/chats/{id}/git/diff", get(git::git_diff))
        .route("/api/chats/{id}/git/stage", post(git::git_stage))
        .route("/api/chats/{id}/git/unstage", post(git::git_unstage))
        .route("/api/chats/{id}/git/discard", post(git::git_discard))
        .route("/api/chats/{id}/git/commit", post(git::git_commit))
        // Multipart uploads (custom size cap)
        .merge(upload_route)
        // Projects
        .route(
            "/api/projects",
            get(projects::list_projects).post(projects::create_project),
        )
        .route(
            "/api/projects/{id}",
            patch(projects::rename_project).delete(projects::delete_project),
        )
        .route(
            "/api/projects/{id}/docs",
            get(projects::list_project_docs).put(projects::save_project_doc),
        )
        // External sessions
        .route(
            "/api/external-sessions",
            get(external::list_external_sessions),
        )
        .route(
            "/api/external-sessions/{sessionId}/transcript",
            get(external::get_external_transcript),
        )
        .route(
            "/api/external-sessions/{sessionId}/adopt",
            post(external::adopt_external_session),
        )
        // Web Push
        .route("/api/push/config", get(push::push_config))
        .route(
            "/api/push/subscribe",
            post(push::push_subscribe).delete(push::push_unsubscribe),
        )
        .route("/api/push/unsubscribe", post(push::push_unsubscribe))
        .route("/api/push/test", post(push::push_test))
        // WebSocket gateway (both Node's `/ws?chatId=...&cursor=...` and `/ws/chats/{id}`)
        .route("/ws", get(ws::ws_handler))
        .route("/ws/chats/{id}", get(ws::ws_chat_handler))
        // Static assets + SPA fallback
        .fallback(static_files::static_or_spa_fallback)
        // Auth middleware applies to all `/api/*` routes except `/api/health` and `/api/login`
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            auth::require_auth_middleware,
        ))
        .with_state(state)
}
