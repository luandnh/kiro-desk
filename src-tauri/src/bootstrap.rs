//! Loopback-only, single-use cryptographic cookie bootstrap for the local Tauri WebView.
//!
//! The desktop shell loads `http://127.0.0.1:<port>/__tauri_bootstrap?nonce=<secret>` once
//! on startup (or after a LAN server rebind). This handler verifies that the TCP peer is
//! loopback, validates and consumes the one-time nonce in constant time, mints an `HttpOnly`
//! `kiro-desk.sid` cookie via `AppState::mint_local_session_cookie`, and redirects `302` to
//! the target in-app path. LAN clients on `0.0.0.0:<lanPort>` are always rejected (`403`)
//! and must authenticate via `/api/login`.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{ConnectInfo, Extension, Query, State};
use axum::http::header::{CACHE_CONTROL, LOCATION, SET_COOKIE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use kiro_desk_server::{AppState, build_router};
use rand::RngCore;
use serde::Deserialize;
use subtle::ConstantTimeEq;

pub const BOOTSTRAP_PATH: &str = "/__tauri_bootstrap";

#[derive(Debug, Clone)]
struct PendingNonce {
    secret: String,
    redirect_to: String,
}

/// Single-use cryptographic nonce store for WebView cookie bootstrap.
#[derive(Debug, Default)]
pub struct BootstrapNonce {
    pending: Mutex<Option<PendingNonce>>,
}

impl BootstrapNonce {
    pub fn new() -> Self {
        Self::default()
    }

    /// Generates and stores a fresh 256-bit single-use nonce that redirects to `next_path`.
    pub fn issue(&self, next_path: Option<&str>) -> String {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let secret = hex::encode(bytes);
        let redirect_to = sanitize_next_path(next_path);
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(PendingNonce {
            secret: secret.clone(),
            redirect_to,
        });
        secret
    }

    /// Validates `candidate` in constant time and consumes it if it matches.
    pub fn consume(&self, candidate: &str) -> Option<String> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let expected = guard.as_ref()?;
        let matches = candidate.len() == expected.secret.len()
            && bool::from(candidate.as_bytes().ct_eq(expected.secret.as_bytes()));
        if matches {
            guard.take().map(|entry| entry.redirect_to)
        } else {
            None
        }
    }
}

/// Returns `true` only for loopback IPv4, IPv6, or IPv4-mapped IPv6 addresses.
pub fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// Ensures the redirect target is a relative same-origin path (blocks open redirects).
pub fn sanitize_next_path(raw: Option<&str>) -> String {
    let Some(path) = raw.map(str::trim) else {
        return "/".to_string();
    };
    if !path.starts_with('/') || path.starts_with("//") || path.starts_with("/\\") {
        return "/".to_string();
    }
    if path.contains('\r') || path.contains('\n') {
        return "/".to_string();
    }
    path.to_string()
}

#[derive(Clone)]
struct BootstrapState {
    app: Arc<AppState>,
    nonce: Arc<BootstrapNonce>,
}

#[derive(Debug, Default, Deserialize)]
struct BootstrapQuery {
    #[serde(default)]
    nonce: Option<String>,
}

async fn tauri_bootstrap_handler(
    State(bs): State<BootstrapState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    Query(query): Query<BootstrapQuery>,
) -> Response {
    let is_loopback = connect_info
        .map(|Extension(ConnectInfo(addr))| is_loopback_ip(addr.ip()))
        .unwrap_or(false);
    if !is_loopback {
        return StatusCode::FORBIDDEN.into_response();
    }

    let Some(candidate) = query.nonce.as_deref() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some(redirect_to) = bs.nonce.consume(candidate) else {
        return StatusCode::FORBIDDEN.into_response();
    };

    let cookie = match bs.app.mint_local_session_cookie(Some("Kiro Desk Desktop")) {
        Ok(c) => c,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie.set_cookie_header) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    if let Ok(loc) = HeaderValue::from_str(&redirect_to) {
        resp.headers_mut().insert(LOCATION, loc);
    } else {
        resp.headers_mut()
            .insert(LOCATION, HeaderValue::from_static("/"));
    }
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Builds the full Kiro Desk Axum router augmented with the loopback-only Tauri WebView
/// cookie bootstrap route.
pub fn build_desktop_router(state: Arc<AppState>, nonce: Arc<BootstrapNonce>) -> Router {
    let bootstrap_router = Router::new()
        .route(BOOTSTRAP_PATH, get(tauri_bootstrap_handler))
        .with_state(BootstrapState {
            app: Arc::clone(&state),
            nonce,
        });

    bootstrap_router.merge(build_router(state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::http::header::COOKIE;
    use kiro_desk_core::config::Config;
    use kiro_desk_core::db::Database;
    use tempfile::tempdir;
    use tower::ServiceExt;

    fn test_app(dir: &std::path::Path) -> (Router, Arc<BootstrapNonce>) {
        let mut config = Config::load_with(|_| None, dir, dir);
        config.token = "lan-secret-token-never-given-to-js".to_string();
        config.kiro_desk_data_dir = dir.join("data");
        config.kiro_sessions_dir = dir.join("sessions");
        config.file_root = dir.to_path_buf();
        config.default_cwd = dir.to_path_buf();
        let db = Arc::new(Database::open(&config.kiro_desk_data_dir).unwrap());
        let state = Arc::new(AppState::new(config, db));
        let nonce = Arc::new(BootstrapNonce::new());
        let router = build_desktop_router(state, Arc::clone(&nonce));
        (router, nonce)
    }

    fn request_from(uri: &str, peer: SocketAddr) -> Request<Body> {
        let mut req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(peer));
        req
    }

    #[tokio::test]
    async fn bootstrap_rejects_non_loopback_bad_nonce_and_reuse_and_mints_valid_cookie() {
        let dir = tempdir().unwrap();
        let (router, nonce_store) = test_app(dir.path());
        let valid_nonce = nonce_store.issue(Some("/c/chat-42?tab=files"));

        let lan_v4: SocketAddr = "192.168.1.50:51234".parse().unwrap();
        let lan_v6_mapped: SocketAddr = "[::ffff:192.168.1.50]:51235".parse().unwrap();
        let loopback_v4: SocketAddr = "127.0.0.1:51236".parse().unwrap();

        // 1. Non-loopback IPv4 with valid nonce must be rejected (403) without consuming nonce.
        let resp = router
            .clone()
            .oneshot(request_from(
                &format!("{BOOTSTRAP_PATH}?nonce={valid_nonce}"),
                lan_v4,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(resp.headers().get(SET_COOKIE).is_none());

        // 2. Non-loopback IPv4-mapped IPv6 with valid nonce must also be rejected (403).
        let resp = router
            .clone()
            .oneshot(request_from(
                &format!("{BOOTSTRAP_PATH}?nonce={valid_nonce}"),
                lan_v6_mapped,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 3. Loopback with missing or wrong nonce must be rejected (403).
        let resp = router
            .clone()
            .oneshot(request_from(BOOTSTRAP_PATH, loopback_v4))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = router
            .clone()
            .oneshot(request_from(
                &format!("{BOOTSTRAP_PATH}?nonce=wrong-nonce"),
                loopback_v4,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 4. Loopback with valid nonce succeeds (302), sets HttpOnly cookie, and redirects.
        let resp = router
            .clone()
            .oneshot(request_from(
                &format!("{BOOTSTRAP_PATH}?nonce={valid_nonce}"),
                loopback_v4,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FOUND);
        assert_eq!(
            resp.headers().get(LOCATION).unwrap().to_str().unwrap(),
            "/c/chat-42?tab=files"
        );
        let set_cookie = resp
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(set_cookie.starts_with("kiro-desk.sid="));
        assert!(set_cookie.contains("HttpOnly"));

        // 5. Reusing the exact same nonce from loopback must be rejected (403).
        let resp = router
            .clone()
            .oneshot(request_from(
                &format!("{BOOTSTRAP_PATH}?nonce={valid_nonce}"),
                loopback_v4,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(resp.headers().get(SET_COOKIE).is_none());

        // 6. The minted cookie actually authenticates protected `/api/chats` while unauthenticated fails.
        let unauth = router
            .clone()
            .oneshot(request_from("/api/chats", lan_v4))
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let cookie_pair = set_cookie.split(';').next().unwrap();
        let mut authed_req = Request::builder()
            .uri("/api/chats")
            .header(COOKIE, cookie_pair)
            .body(Body::empty())
            .unwrap();
        authed_req.extensions_mut().insert(ConnectInfo(loopback_v4));
        let authed = router.oneshot(authed_req).await.unwrap();
        assert_eq!(authed.status(), StatusCode::OK);
    }

    #[test]
    fn sanitize_next_path_blocks_open_redirects() {
        assert_eq!(sanitize_next_path(None), "/");
        assert_eq!(sanitize_next_path(Some("/new")), "/new");
        assert_eq!(sanitize_next_path(Some("/c/abc?foo=1")), "/c/abc?foo=1");
        assert_eq!(sanitize_next_path(Some("//evil.com")), "/");
        assert_eq!(sanitize_next_path(Some("/\\evil.com")), "/");
        assert_eq!(sanitize_next_path(Some("https://evil.com")), "/");
        assert_eq!(sanitize_next_path(Some("/ok\r\nSet-Cookie: bad")), "/");
    }

    #[test]
    fn loopback_ip_check_handles_v4_v6_and_mapped() {
        assert!(is_loopback_ip("127.0.0.1".parse().unwrap()));
        assert!(is_loopback_ip("::1".parse().unwrap()));
        assert!(is_loopback_ip("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!is_loopback_ip("192.168.1.10".parse().unwrap()));
        assert!(!is_loopback_ip("::ffff:192.168.1.10".parse().unwrap()));
        assert!(!is_loopback_ip("fe80::1".parse().unwrap()));
    }

    #[tokio::test]
    async fn real_tcp_bootstrap_redirects_sets_cookie_and_serves_web_assets() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        let dir = tempdir().unwrap();
        let web_dist = dir.path().join("web_dist");
        std::fs::create_dir_all(web_dist.join("assets")).unwrap();
        std::fs::write(
            web_dist.join("index.html"),
            "<!doctype html><html><body><div id=\"root\"></div></body></html>",
        )
        .unwrap();
        std::fs::write(
            web_dist.join("assets/app.js"),
            "console.log('kiro-desk-ok');",
        )
        .unwrap();

        let mut config = Config::load_with(|_| None, dir.path(), dir.path());
        config.token = "lan-secret-token".to_string();
        config.kiro_desk_data_dir = dir.path().join("data");
        config.kiro_sessions_dir = dir.path().join("sessions");
        config.file_root = dir.path().to_path_buf();
        config.default_cwd = dir.path().to_path_buf();
        config.web_dist = web_dist;

        let db = Arc::new(Database::open(&config.kiro_desk_data_dir).unwrap());
        let state = Arc::new(AppState::new(config, db));
        let nonce_store = Arc::new(BootstrapNonce::new());
        let valid_nonce = nonce_store.issue(Some("/"));
        let router = build_desktop_router(state, nonce_store);

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, service).await;
        });

        async fn http_get(addr: SocketAddr, path: &str, cookie: Option<&str>) -> String {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            let cookie_line = cookie
                .map(|c| format!("Cookie: {c}\r\n"))
                .unwrap_or_default();
            let req = format!(
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{cookie_line}Connection: close\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.unwrap();
            String::from_utf8_lossy(&buf).into_owned()
        }

        // 1. Bootstrap returns 302 Found with Set-Cookie and Location: /
        let boot = http_get(addr, &format!("{BOOTSTRAP_PATH}?nonce={valid_nonce}"), None).await;
        assert!(
            boot.starts_with("HTTP/1.1 302"),
            "expected 302 from bootstrap, got: {boot}"
        );
        let set_cookie = boot
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("set-cookie").then(|| v.trim())
            })
            .expect("bootstrap response must include Set-Cookie");
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
        assert!(cookie_pair.starts_with("kiro-desk.sid="));

        // 2. `/` serves index.html and `/assets/app.js` serves JS bundle
        let index = http_get(addr, "/", Some(&cookie_pair)).await;
        assert!(index.starts_with("HTTP/1.1 200"));
        assert!(index.contains("<div id=\"root\"></div>"));

        let asset = http_get(addr, "/assets/app.js", Some(&cookie_pair)).await;
        assert!(asset.starts_with("HTTP/1.1 200"));
        assert!(asset.contains("kiro-desk-ok"));

        // 3. Authenticated `/api/chats` succeeds with the bootstrapped cookie
        let chats = http_get(addr, "/api/chats", Some(&cookie_pair)).await;
        assert!(
            chats.starts_with("HTTP/1.1 200"),
            "expected 200 from /api/chats, got: {chats}"
        );

        server.abort();
    }
}
