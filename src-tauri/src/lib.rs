//! Kiro Desk Tauri v2 desktop shell: embeds `kiro-desk-server` in-process, injects the
//! `window.kiroDesktop` bridge, manages tray/notifications/window state, and handles
//! single-instance and graceful shutdown.

pub mod bootstrap;
pub mod commands;
pub mod notifications;
pub mod shell_env;
pub mod tray;
pub mod window_state;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use kiro_desk_core::config::{Config, read_settings};
use kiro_desk_core::db::Database;
use kiro_desk_core::desktop_settings::{
    DesktopSettings, discover_lan_urls, load_desktop_settings, save_desktop_settings,
    supports_open_at_login,
};
use kiro_desk_core::paths::{config_file_path_with, data_dir_path_with, home_dir};
use kiro_desk_mcp::agent_file::install_agent_file;
use kiro_desk_server::AppState;
use rand::RngCore;
use tauri::{
    AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;
use tokio::net::TcpListener;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use url::Url;

use crate::bootstrap::{BOOTSTRAP_PATH, BootstrapNonce, build_desktop_router};
use crate::commands::{
    DesktopServerInfo, DesktopSettingsSnapshot, LanAccessResult, is_allowed_external_url,
};
use crate::tray::{TrayViewState, setup_tray, update_tray};
use crate::window_state::{
    DisplayArea, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, WindowBounds, clamp_window_bounds,
    load_window_state, save_window_state,
};

#[derive(Debug, Clone)]
pub struct DesktopPaths {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub config_file: PathBuf,
    pub desktop_settings_path: PathBuf,
    pub window_state_path: PathBuf,
    pub web_dist: PathBuf,
}

struct RunningServer {
    base_url: String,
    port: u16,
    token: String,
    state: Arc<AppState>,
    bootstrap: Arc<BootstrapNonce>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: tauri::async_runtime::JoinHandle<()>,
    notif_task: tauri::async_runtime::JoinHandle<()>,
}

struct RuntimeInner {
    settings: DesktopSettings,
    server: Option<RunningServer>,
    running_count: usize,
    waiting_count: usize,
    lan_change_in_flight: bool,
    last_notification_route: Option<String>,
}

pub struct DesktopRuntime {
    pub paths: DesktopPaths,
    pub shell_env: HashMap<String, String>,
    pub app_version: String,
    allowed_origin: RwLock<String>,
    inner: AsyncMutex<RuntimeInner>,
    quitting: AtomicBool,
    quit_in_progress: AtomicBool,
}

impl DesktopRuntime {
    fn new(
        paths: DesktopPaths,
        shell_env: HashMap<String, String>,
        settings: DesktopSettings,
        app_version: String,
    ) -> Self {
        Self {
            paths,
            shell_env,
            app_version,
            allowed_origin: RwLock::new(String::new()),
            inner: AsyncMutex::new(RuntimeInner {
                settings,
                server: None,
                running_count: 0,
                waiting_count: 0,
                lan_change_in_flight: false,
                last_notification_route: None,
            }),
            quitting: AtomicBool::new(false),
            quit_in_progress: AtomicBool::new(false),
        }
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    fn set_allowed_origin(&self, base_url: &str) {
        if let Ok(parsed) = Url::parse(base_url) {
            let origin = parsed.origin().ascii_serialization();
            if let Ok(mut guard) = self.allowed_origin.write() {
                *guard = origin;
            }
        }
    }

    fn is_same_origin(&self, target: &Url) -> bool {
        let Ok(guard) = self.allowed_origin.read() else {
            return false;
        };
        !guard.is_empty() && target.origin().ascii_serialization() == *guard
    }

    fn resolve_lan_token(&self) -> String {
        let file_cfg = read_settings(&self.paths.config_file);
        if let Some(tok) = file_cfg
            .get("token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return tok.to_string();
        }
        generate_ephemeral_token()
    }

    async fn start_server_instance(
        self: &Arc<Self>,
        app: &AppHandle,
        settings: &DesktopSettings,
    ) -> Result<RunningServer, String> {
        let host = if settings.lan_access {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        let requested_port = if settings.lan_access {
            settings.lan_port
        } else {
            0
        };
        let token = if settings.lan_access {
            self.resolve_lan_token()
        } else {
            generate_ephemeral_token()
        };

        let mut config = Config::load_with(
            |name| self.shell_env.get(name).cloned(),
            &self.paths.home,
            &self.paths.home,
        );
        config.host = host.to_string();
        config.port = requested_port;
        config.token = token.clone();
        config.kiro_desk_data_dir = self.paths.data_dir.clone();
        config.web_dist = self.paths.web_dist.clone();
        config.config_file = self.paths.config_file.clone();

        let db = Arc::new(
            Database::open(&config.kiro_desk_data_dir)
                .map_err(|e| format!("Failed to open database: {e}"))?,
        );
        let state = Arc::new(AppState::new(config.clone(), db));
        let bootstrap = Arc::new(BootstrapNonce::new());
        let router = build_desktop_router(Arc::clone(&state), Arc::clone(&bootstrap));

        let listener = TcpListener::bind((host, requested_port))
            .await
            .map_err(|e| format!("Failed to bind {host}:{requested_port}: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("Failed to read bound address: {e}"))?;
        let bound_port = local_addr.port();
        let base_url = format!("http://127.0.0.1:{bound_port}");

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let server_task = tauri::async_runtime::spawn(async move {
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, service)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        let notif_task = notifications::spawn_notification_listener(
            app.clone(),
            Arc::clone(self),
            Arc::clone(&state),
        );

        Ok(RunningServer {
            base_url,
            port: bound_port,
            token,
            state,
            bootstrap,
            shutdown_tx: Some(shutdown_tx),
            server_task,
            notif_task,
        })
    }

    async fn stop_server_instance(mut srv: RunningServer) {
        srv.notif_task.abort();
        srv.state.manager.dispose_all_and_wait().await;
        if let Some(tx) = srv.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), srv.server_task).await;
    }

    fn snapshot_from(inner: &RuntimeInner, app_version: &str) -> DesktopSettingsSnapshot {
        let lan_urls = Self::lan_urls_from(inner);
        DesktopSettingsSnapshot {
            lan_access: inner.settings.lan_access,
            lan_port: inner.settings.lan_port,
            lan_urls,
            open_at_login: inner.settings.open_at_login,
            can_set_open_at_login: supports_open_at_login(),
            app_version: app_version.to_string(),
        }
    }

    fn lan_urls_from(inner: &RuntimeInner) -> Vec<String> {
        if !inner.settings.lan_access {
            return Vec::new();
        }
        let Some(srv) = inner.server.as_ref() else {
            return Vec::new();
        };
        discover_lan_urls(srv.port)
    }

    fn tray_view_from(inner: &RuntimeInner) -> TrayViewState {
        TrayViewState {
            running_count: inner.running_count,
            waiting_count: inner.waiting_count,
            open_at_login: inner.settings.open_at_login,
            lan_urls: Self::lan_urls_from(inner),
        }
    }

    pub async fn server_info(&self) -> Result<DesktopServerInfo, String> {
        let guard = self.inner.lock().await;
        let Some(srv) = guard.server.as_ref() else {
            return Err("Embedded server is not running".to_string());
        };
        let lan_urls = Self::lan_urls_from(&guard);
        let lan_url = lan_urls.first().cloned();
        Ok(DesktopServerInfo {
            url: srv.base_url.clone(),
            lan_url,
            lan_access: guard.settings.lan_access,
            lan_urls,
            port: srv.port,
        })
    }

    pub async fn base_url(&self) -> Option<String> {
        let guard = self.inner.lock().await;
        guard.server.as_ref().map(|s| s.base_url.clone())
    }

    pub async fn settings_snapshot(&self) -> DesktopSettingsSnapshot {
        let guard = self.inner.lock().await;
        Self::snapshot_from(&guard, &self.app_version)
    }

    pub async fn lan_token_for_clipboard(&self) -> Option<String> {
        let guard = self.inner.lock().await;
        if !guard.settings.lan_access {
            return None;
        }
        guard.server.as_ref().map(|s| s.token.clone())
    }

    pub async fn running_count(&self) -> usize {
        self.inner.lock().await.running_count
    }

    pub async fn update_counts(&self, app: &AppHandle, running: usize, waiting: usize) {
        let view = {
            let mut guard = self.inner.lock().await;
            guard.running_count = running;
            guard.waiting_count = waiting;
            Self::tray_view_from(&guard)
        };
        update_tray(app, &view);
    }

    pub async fn set_last_notification_route(&self, route: String) {
        let mut guard = self.inner.lock().await;
        guard.last_notification_route = Some(route);
    }

    pub async fn update_open_at_login(
        &self,
        app: &AppHandle,
        enabled: bool,
    ) -> DesktopSettingsSnapshot {
        let (snapshot, view) = {
            let mut guard = self.inner.lock().await;
            guard.settings.open_at_login = enabled;
            let _ = save_desktop_settings(&self.paths.desktop_settings_path, &guard.settings);
            (
                Self::snapshot_from(&guard, &self.app_version),
                Self::tray_view_from(&guard),
            )
        };
        apply_open_at_login(app, enabled);
        update_tray(app, &view);
        snapshot
    }

    pub async fn set_lan_access(
        self: &Arc<Self>,
        app: &AppHandle,
        enabled: bool,
    ) -> LanAccessResult {
        let (previous_settings, next_settings, old_server) = {
            let mut guard = self.inner.lock().await;
            if guard.lan_change_in_flight {
                return LanAccessResult {
                    ok: false,
                    error: Some("LAN access change is already in progress.".to_string()),
                    settings: Self::snapshot_from(&guard, &self.app_version),
                };
            }
            if guard.server.is_none() {
                return LanAccessResult {
                    ok: false,
                    error: Some("Embedded server is not running.".to_string()),
                    settings: Self::snapshot_from(&guard, &self.app_version),
                };
            }
            if guard.settings.lan_access == enabled {
                return LanAccessResult {
                    ok: true,
                    error: None,
                    settings: Self::snapshot_from(&guard, &self.app_version),
                };
            }
            if guard.running_count > 0 {
                return LanAccessResult {
                    ok: false,
                    error: Some(
                        "Wait for running tasks to finish before changing LAN access.".to_string(),
                    ),
                    settings: Self::snapshot_from(&guard, &self.app_version),
                };
            }

            guard.lan_change_in_flight = true;
            let prev = guard.settings.clone();
            let mut next = prev.clone();
            next.lan_access = enabled;
            let srv = guard.server.take();
            (prev, next, srv)
        };

        // Preserve current in-app path across server restart.
        let next_path = current_window_path(app);

        if let Some(srv) = old_server {
            Self::stop_server_instance(srv).await;
        }

        match self.start_server_instance(app, &next_settings).await {
            Ok(started) => {
                let bootstrap_url = issue_bootstrap_url(&started, next_path.as_deref());
                self.set_allowed_origin(&started.base_url);

                let (snapshot, view) = {
                    let mut guard = self.inner.lock().await;
                    guard.settings = next_settings;
                    let _ =
                        save_desktop_settings(&self.paths.desktop_settings_path, &guard.settings);
                    guard.server = Some(started);
                    guard.lan_change_in_flight = false;
                    (
                        Self::snapshot_from(&guard, &self.app_version),
                        Self::tray_view_from(&guard),
                    )
                };

                navigate_main_window(app, &bootstrap_url);
                update_tray(app, &view);
                LanAccessResult {
                    ok: true,
                    error: None,
                    settings: snapshot,
                }
            }
            Err(err_msg) => {
                // Attempt recovery back to previous settings.
                let recovered = self
                    .start_server_instance(app, &previous_settings)
                    .await
                    .ok();
                let bootstrap_url = recovered
                    .as_ref()
                    .map(|srv| issue_bootstrap_url(srv, next_path.as_deref()));

                if let Some(srv) = recovered.as_ref() {
                    self.set_allowed_origin(&srv.base_url);
                }

                let (snapshot, view) = {
                    let mut guard = self.inner.lock().await;
                    guard.settings = previous_settings;
                    guard.server = recovered;
                    guard.lan_change_in_flight = false;
                    (
                        Self::snapshot_from(&guard, &self.app_version),
                        Self::tray_view_from(&guard),
                    )
                };

                if let Some(url) = bootstrap_url {
                    navigate_main_window(app, &url);
                }
                update_tray(app, &view);
                LanAccessResult {
                    ok: false,
                    error: Some(err_msg),
                    settings: snapshot,
                }
            }
        }
    }

    pub async fn shutdown(&self) {
        let srv = {
            let mut guard = self.inner.lock().await;
            guard.server.take()
        };
        if let Some(srv) = srv {
            Self::stop_server_instance(srv).await;
        }
    }
}

fn generate_ephemeral_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn issue_bootstrap_url(srv: &RunningServer, next_path: Option<&str>) -> String {
    let nonce = srv.bootstrap.issue(next_path);
    format!("{}{}?nonce={}", srv.base_url, BOOTSTRAP_PATH, nonce)
}

fn apply_open_at_login(app: &AppHandle, enabled: bool) {
    if !supports_open_at_login() {
        return;
    }
    let mgr = app.autolaunch();
    if enabled {
        let _ = mgr.enable();
    } else {
        let _ = mgr.disable();
    }
}

fn is_valid_web_dist(dir: &Path) -> bool {
    dir.join("index.html").is_file() && dir.join("assets").is_dir()
}

fn resolve_web_dist(app: &AppHandle, env: &HashMap<String, String>) -> PathBuf {
    if let Some(explicit) = env
        .get("KIRO_DESK_WEB_DIST")
        .filter(|s| !s.trim().is_empty())
    {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return p;
        }
    }

    let dev_dist = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web/dist");
    #[cfg(debug_assertions)]
    if is_valid_web_dist(&dev_dist) {
        return dev_dist;
    }

    if let Ok(res_dir) = app.path().resource_dir() {
        for rel in ["web", "web/dist"] {
            let candidate = res_dir.join(rel);
            if is_valid_web_dist(&candidate) {
                return candidate;
            }
        }
    }

    if is_valid_web_dist(&dev_dist) {
        return dev_dist;
    }
    PathBuf::from("web/dist")
}

fn resolve_desktop_paths(app: &AppHandle, env: &HashMap<String, String>) -> DesktopPaths {
    let home = home_dir();
    let xdg = env.get("XDG_CONFIG_HOME").map(String::as_str);
    let data_env = env.get("KIRO_DESK_DATA_DIR").map(String::as_str);
    let config_file = config_file_path_with(xdg, &home);
    let data_dir = data_dir_path_with(data_env, &home);
    let desktop_settings_path = data_dir.join("desktop-settings.json");
    let window_state_path = data_dir.join("window-state.json");
    let web_dist = resolve_web_dist(app, env);
    DesktopPaths {
        home,
        data_dir,
        config_file,
        desktop_settings_path,
        window_state_path,
        web_dist,
    }
}

/// Platform identifier matching Node's `process.platform` (`'darwin'`, `'win32'`, `'linux'`).
pub const fn desktop_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    }
}

/// Builds the Tauri `initialization_script` that defines `window.kiroDesktop` matching
/// `desktop/src/preload.ts` 1:1 (plus WKWebView macOS titlebar drag support).
pub fn build_initialization_script() -> String {
    let platform = desktop_platform();
    format!(
        r#"(function () {{
  if (window.kiroDesktop && window.kiroDesktop.isDesktop) return;
  var invoke = function (cmd, args) {{
    var internals = window.__TAURI_INTERNALS__;
    if (!internals || typeof internals.invoke !== 'function') {{
      return Promise.reject(new Error('Tauri IPC bridge is unavailable'));
    }}
    return internals.invoke(cmd, args || {{}});
  }};

  Object.defineProperty(window, 'kiroDesktop', {{
    configurable: true,
    enumerable: true,
    value: Object.freeze({{
      isDesktop: true,
      platform: '{platform}',
      pickDirectory: function () {{ return invoke('pick_directory'); }},
      openExternal: function (url) {{ return invoke('open_external', {{ url: url }}); }},
      getServerInfo: function () {{ return invoke('get_server_info'); }},
      getDesktopSettings: function () {{ return invoke('get_desktop_settings'); }},
      setOpenAtLogin: function (enabled) {{ return invoke('set_open_at_login', {{ enabled: Boolean(enabled) }}); }},
      setLanAccess: function (enabled) {{ return invoke('set_lan_access', {{ enabled: Boolean(enabled) }}); }},
      copyLanToken: function () {{ return invoke('copy_lan_token'); }},
    }}),
  }});

  if ('{platform}' === 'darwin') {{
    document.addEventListener('mousedown', function (e) {{
      if (e.button !== 0 || e.detail > 1) return;
      var target = e.target;
      if (!target || typeof target.closest !== 'function') return;
      if (!target.closest('.sidebar-head, .chat-head, .chats-head')) return;
      if (target.closest('button, a, input, select, textarea, [role="button"], [role="menu"]')) return;
      invoke('plugin:window|start_dragging').catch(function () {{}});
    }});
  }}
}})();"#
    )
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn current_window_path(app: &AppHandle) -> Option<String> {
    let win = app.get_webview_window("main")?;
    let url = win.url().ok()?;
    let mut path = url.path().to_string();
    if let Some(q) = url.query() {
        path.push('?');
        path.push_str(q);
    }
    Some(path)
}

fn navigate_main_window(app: &AppHandle, target_url: &str) {
    if let Some(win) = app.get_webview_window("main")
        && let Ok(parsed) = Url::parse(target_url)
    {
        let _ = win.navigate(parsed);
    }
}

pub async fn navigate_to(app: &AppHandle, runtime: &DesktopRuntime, route: &str) {
    show_main_window(app);
    let Some(base_url) = runtime.base_url().await else {
        return;
    };
    let clean = if route.starts_with('/') {
        route.to_string()
    } else {
        format!("/{route}")
    };
    navigate_main_window(app, &format!("{base_url}{clean}"));
}

pub fn open_settings_in_window(app: &AppHandle) {
    show_main_window(app);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.eval("document.querySelector('.sidebar-foot .snav-item')?.click();");
    }
}

fn persist_window_bounds(win: &WebviewWindow, path: &Path) {
    let maximized = win.is_maximized().unwrap_or(false);
    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    let Ok(pos) = win.outer_position() else {
        return;
    };
    let Ok(size) = win.inner_size() else {
        return;
    };
    let bounds = WindowBounds {
        x: Some((f64::from(pos.x) / scale).round() as i32),
        y: Some((f64::from(pos.y) / scale).round() as i32),
        width: (f64::from(size.width) / scale).round().max(1.0) as u32,
        height: (f64::from(size.height) / scale).round().max(1.0) as u32,
        maximized,
    };
    let _ = save_window_state(path, &bounds);
}

fn collect_display_areas(app: &AppHandle) -> Vec<DisplayArea> {
    let Ok(monitors) = app.available_monitors() else {
        return Vec::new();
    };
    monitors
        .into_iter()
        .map(|m| {
            let scale = m.scale_factor().max(0.5);
            let wa = m.work_area();
            DisplayArea {
                x: (f64::from(wa.position.x) / scale).round() as i32,
                y: (f64::from(wa.position.y) / scale).round() as i32,
                width: (f64::from(wa.size.width) / scale).round().max(1.0) as u32,
                height: (f64::from(wa.size.height) / scale).round().max(1.0) as u32,
            }
        })
        .collect()
}

fn create_main_window(
    app: &AppHandle,
    runtime: Arc<DesktopRuntime>,
    bootstrap_url: &str,
) -> tauri::Result<WebviewWindow> {
    let displays = collect_display_areas(app);
    let saved = load_window_state(&runtime.paths.window_state_path);
    let bounds = clamp_window_bounds(saved.as_ref(), &displays);

    let parsed_url = Url::parse(bootstrap_url)
        .map_err(|e| tauri::Error::AssetNotFound(format!("Invalid bootstrap URL: {e}")))?;

    let rt_nav = Arc::clone(&runtime);
    let app_nav = app.clone();
    let app_popup = app.clone();

    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(parsed_url))
        .title("Kiro Desk")
        .inner_size(f64::from(bounds.width), f64::from(bounds.height))
        .min_inner_size(f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT))
        .initialization_script(build_initialization_script())
        .on_navigation(move |url| {
            if matches!(url.as_str(), "about:blank" | "about:srcdoc") || rt_nav.is_same_origin(url)
            {
                return true;
            }
            if is_allowed_external_url(url.as_str()) {
                let _ = app_nav.opener().open_url(url.as_str(), None::<&str>);
            }
            false
        })
        .on_new_window(move |url, _features| {
            if is_allowed_external_url(url.as_str()) {
                let _ = app_popup.opener().open_url(url.as_str(), None::<&str>);
            }
            tauri::webview::NewWindowResponse::Deny
        });

    if let (Some(x), Some(y)) = (bounds.x, bounds.y) {
        builder = builder.position(f64::from(x), f64::from(y));
    }

    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
    }

    let win = builder.build()?;
    if bounds.maximized {
        let _ = win.maximize();
    }

    let win_ref = win.clone();
    let rt_events = Arc::clone(&runtime);
    win.on_window_event(move |event| match event {
        WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
            persist_window_bounds(&win_ref, &rt_events.paths.window_state_path);
        }
        WindowEvent::CloseRequested { api, .. } => {
            persist_window_bounds(&win_ref, &rt_events.paths.window_state_path);
            if !rt_events.is_quitting() {
                api.prevent_close();
                let _ = win_ref.hide();
            }
        }
        _ => {}
    });

    Ok(win)
}

pub async fn confirm_and_quit(app: AppHandle, runtime: Arc<DesktopRuntime>) {
    if runtime
        .quit_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    let running = runtime.running_count().await;
    if running > 0 {
        let message = if running == 1 {
            "1 Kiro task is still running in the background.\n\nQuitting stops the local Kiro Desk server and interrupts active turns."
                .to_string()
        } else {
            format!(
                "{running} Kiro tasks are still running in the background.\n\nQuitting stops the local Kiro Desk server and interrupts active turns."
            )
        };

        let (tx, rx) = oneshot::channel();
        app.dialog()
            .message(message)
            .title("Quit Kiro Desk?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Quit Anyway".to_string(),
                "Cancel".to_string(),
            ))
            .show(move |confirmed| {
                let _ = tx.send(confirmed);
            });

        let confirmed = rx.await.unwrap_or(false);
        if !confirmed {
            runtime.quit_in_progress.store(false, Ordering::SeqCst);
            return;
        }
    }

    runtime.quitting.store(true, Ordering::SeqCst);
    runtime.shutdown().await;
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let shell_env = shell_env::resolve_login_shell_env();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            commands::pick_directory,
            commands::open_external,
            commands::get_server_info,
            commands::get_desktop_settings,
            commands::set_open_at_login,
            commands::set_lan_access,
            commands::copy_lan_token,
        ])
        .setup(move |app| {
            let handle = app.handle();
            let paths = resolve_desktop_paths(handle, &shell_env);

            // Install/refresh ~/.kiro/agents/kiro-desk.json pointing mcpServers["kiro-desk"]
            // to `<current_exe> mcp` so kiro-cli can run MCP tools via this bundled binary.
            let _ = install_agent_file(&paths.home, &paths.data_dir);

            let settings = load_desktop_settings(&paths.desktop_settings_path);
            apply_open_at_login(handle, settings.open_at_login);

            let version = app.package_info().version.to_string();
            let runtime = Arc::new(DesktopRuntime::new(
                paths,
                shell_env,
                settings.clone(),
                version,
            ));

            let (bootstrap_url, tray_view) = tauri::async_runtime::block_on(async {
                let started = runtime
                    .start_server_instance(handle, &settings)
                    .await
                    .map_err(std::io::Error::other)?;
                let bootstrap_url = issue_bootstrap_url(&started, Some("/"));
                runtime.set_allowed_origin(&started.base_url);

                let tray_view = {
                    let mut guard = runtime.inner.lock().await;
                    guard.server = Some(started);
                    DesktopRuntime::tray_view_from(&guard)
                };
                Ok::<(String, TrayViewState), std::io::Error>((bootstrap_url, tray_view))
            })?;

            app.manage(Arc::clone(&runtime));
            setup_tray(handle, Arc::clone(&runtime), &tray_view)?;
            let _ = create_main_window(handle, Arc::clone(&runtime), &bootstrap_url)?;

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Kiro Desk Tauri application");

    app.run(|app_handle, event| match event {
        RunEvent::ExitRequested { api, .. } => {
            let runtime = app_handle.state::<Arc<DesktopRuntime>>().inner().clone();
            if !runtime.is_quitting() {
                api.prevent_exit();
                let app_h = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    confirm_and_quit(app_h, runtime).await;
                });
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => {
            show_main_window(app_handle);
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialization_script_exposes_complete_kiro_desktop_bridge() {
        let script = build_initialization_script();
        assert!(script.contains("window, 'kiroDesktop'"));
        assert!(script.contains("isDesktop: true"));
        assert!(script.contains(&format!("platform: '{}'", desktop_platform())));
        for cmd in [
            "pick_directory",
            "open_external",
            "get_server_info",
            "get_desktop_settings",
            "set_open_at_login",
            "set_lan_access",
            "copy_lan_token",
        ] {
            assert!(
                script.contains(cmd),
                "init script missing Tauri command {cmd}"
            );
        }
        // Never embeds any server token in the injected script.
        assert!(!script.contains("KIRO_DESK_TOKEN"));
    }
}
