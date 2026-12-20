//! Shared HTTP/WebSocket application state (`AppState`), embeddable in-process by
//! both `kiro-desk-cli` and the Tauri desktop shell.

use std::sync::Arc;
use std::time::Instant;

use kiro_desk_core::auth::{
    LOGIN_TTL_SECONDS, LoginStore, SESSION_COOKIE_NAME, extract_session_cookie_from_header,
};
use kiro_desk_core::config::Config;
use kiro_desk_core::db::{Database, DbResult};
use kiro_desk_core::rate_limit::AttemptLimiter;

use crate::session::{SessionManager, SessionManagerOptions};
use crate::util::kiro_cli::KiroCliService;

/// Default directory watcher debounce window (matches `DEBOUNCE_MS` in `dirWatchers.ts`).
pub const DEFAULT_WS_DEBOUNCE_MS: u64 = 200;

/// Minted session cookie returned for embedding in a local desktop WebView or HTTP client.
#[derive(Debug, Clone)]
pub struct LocalSessionCookie {
    pub login_id: String,
    pub token: String,
    /// Ready for an HTTP `Cookie` request header (`kiro-desk.sid=<token>`).
    pub cookie_header: String,
    /// Ready for an HTTP `Set-Cookie` response header.
    pub set_cookie_header: String,
}

/// Shared state for the Axum router and WebSocket gateway.
pub struct AppState {
    pub config: Config,
    pub db: Arc<Database>,
    pub manager: Arc<SessionManager>,
    pub kiro_cli: Arc<KiroCliService>,
    pub login_limiter: Arc<AttemptLimiter>,
    pub started_at: Instant,
    pub version: String,
    pub ws_debounce_ms: u64,
}

impl AppState {
    /// Creates an [`AppState`] wired with `KiroCliService` defaults for model, effort, and agent.
    pub fn new(config: Config, db: Arc<Database>) -> Self {
        Self::with_manager_options(config, db, SessionManagerOptions::default())
    }

    /// Creates an [`AppState`] with custom [`SessionManagerOptions`] (e.g. mock ACP spawn
    /// config or custom ring-buffer size). Any unset default callbacks are filled from
    /// [`KiroCliService`].
    pub fn with_manager_options(
        config: Config,
        db: Arc<Database>,
        mut opts: SessionManagerOptions,
    ) -> Self {
        let kiro_cli = Arc::new(KiroCliService::new(config.clone(), Arc::clone(&db)));

        if opts.default_model.is_none() {
            let cli = Arc::clone(&kiro_cli);
            opts.default_model = Some(Arc::new(move || {
                let cli = Arc::clone(&cli);
                Box::pin(async move { cli.default_model_id().await })
            }));
        }
        if opts.default_effort.is_none() {
            let cli = Arc::clone(&kiro_cli);
            opts.default_effort = Some(Arc::new(move |model_id| {
                let cli = Arc::clone(&cli);
                Box::pin(async move { cli.default_effort_for(model_id.as_deref()).await })
            }));
        }
        if opts.default_agent.is_none() {
            let cli = Arc::clone(&kiro_cli);
            opts.default_agent = Some(Arc::new(move || {
                let cli = Arc::clone(&cli);
                Box::pin(async move { cli.configured_default_agent().await })
            }));
        }

        let manager = Arc::new(SessionManager::with_options(
            config.clone(),
            Arc::clone(&db),
            opts,
        ));
        Self::from_parts(config, db, manager, kiro_cli)
    }

    pub fn from_parts(
        config: Config,
        db: Arc<Database>,
        manager: Arc<SessionManager>,
        kiro_cli: Arc<KiroCliService>,
    ) -> Self {
        Self {
            config,
            db,
            manager,
            kiro_cli,
            login_limiter: Arc::new(AttemptLimiter::login_default()),
            started_at: Instant::now(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            ws_debounce_ms: DEFAULT_WS_DEBOUNCE_MS,
        }
    }

    pub fn auth_enabled(&self) -> bool {
        self.config.auth_enabled()
    }

    pub fn uptime_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    /// Returns `true` if `cookie_header` carries a valid, non-expired session cookie.
    pub fn has_valid_session(&self, cookie_header: Option<&str>) -> bool {
        let token = extract_session_cookie_from_header(cookie_header);
        LoginStore::new(&self.db)
            .verify(token.as_deref())
            .ok()
            .flatten()
            .is_some()
    }

    /// Mints a device login and formats its session cookie for embedding in a local
    /// desktop WebView (e.g. Tauri) or automated client.
    pub fn mint_local_session_cookie(
        &self,
        user_agent: Option<&str>,
    ) -> DbResult<LocalSessionCookie> {
        let (token, record) = LoginStore::new(&self.db).create(user_agent)?;
        Ok(LocalSessionCookie {
            login_id: record.id,
            cookie_header: format!("{SESSION_COOKIE_NAME}={token}"),
            set_cookie_header: format_session_set_cookie(&token, false),
            token,
        })
    }
}

/// Formats the `Set-Cookie` header value matching Fastify's `cookieOptions()`.
pub fn format_session_set_cookie(token: &str, secure: bool) -> String {
    let mut header = format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={LOGIN_TTL_SECONDS}"
    );
    if secure {
        header.push_str("; Secure");
    }
    header
}

/// Formats the `Set-Cookie` header value that clears the session cookie.
pub fn format_clear_session_cookie() -> String {
    format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}
