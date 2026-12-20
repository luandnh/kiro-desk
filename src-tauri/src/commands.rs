//! Tauri IPC commands matching `window.kiroDesktop` (`desktop/src/preload.ts` and
//! `web/src/util/desktop.ts`) 1:1.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use url::Url;

use crate::DesktopRuntime;

/// Strictly allows only `http:` and `https:` external URLs.
/// Rejects `file:`, `javascript:`, `data:`, `smb:`, custom schemes, and malformed strings.
pub fn is_allowed_external_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    match Url::parse(trimmed) {
        Ok(parsed) => matches!(parsed.scheme(), "http" | "https"),
        Err(_) => false,
    }
}

/// Server info exposed to the WebView. Deliberately NEVER includes the raw LAN token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopServerInfo {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_url: Option<String>,
    pub lan_access: bool,
    pub lan_urls: Vec<String>,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettingsSnapshot {
    pub lan_access: bool,
    pub lan_port: u16,
    pub lan_urls: Vec<String>,
    pub open_at_login: bool,
    pub can_set_open_at_login: bool,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanAccessResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub settings: DesktopSettingsSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyTokenResult {
    pub ok: bool,
}

#[tauri::command]
pub async fn pick_directory(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |picked| {
        let _ = tx.send(picked);
    });
    let picked = rx
        .await
        .map_err(|_| "Directory picker cancelled".to_string())?;
    Ok(picked.and_then(|fp| {
        fp.into_path()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }))
}

#[tauri::command]
pub async fn open_external(app: AppHandle, url: String) -> Result<bool, String> {
    if !is_allowed_external_url(&url) {
        return Ok(false);
    }
    app.opener()
        .open_url(url.trim(), None::<&str>)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub async fn get_server_info(
    runtime: State<'_, Arc<DesktopRuntime>>,
) -> Result<DesktopServerInfo, String> {
    runtime.server_info().await
}

#[tauri::command]
pub async fn get_desktop_settings(
    runtime: State<'_, Arc<DesktopRuntime>>,
) -> Result<DesktopSettingsSnapshot, String> {
    Ok(runtime.settings_snapshot().await)
}

#[tauri::command]
pub async fn set_open_at_login(
    app: AppHandle,
    runtime: State<'_, Arc<DesktopRuntime>>,
    enabled: bool,
) -> Result<DesktopSettingsSnapshot, String> {
    Ok(runtime.update_open_at_login(&app, enabled).await)
}

#[tauri::command]
pub async fn set_lan_access(
    app: AppHandle,
    runtime: State<'_, Arc<DesktopRuntime>>,
    enabled: bool,
) -> Result<LanAccessResult, String> {
    Ok(runtime.set_lan_access(&app, enabled).await)
}

#[tauri::command]
pub async fn copy_lan_token(
    app: AppHandle,
    runtime: State<'_, Arc<DesktopRuntime>>,
) -> Result<CopyTokenResult, String> {
    // Write directly to the OS clipboard in Rust; never return the raw token to WebView JS.
    let Some(token) = runtime.lan_token_for_clipboard().await else {
        return Ok(CopyTokenResult { ok: false });
    };
    let ok = app.clipboard().write_text(token).is_ok();
    Ok(CopyTokenResult { ok })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_url_validation_allows_only_http_and_https() {
        assert!(is_allowed_external_url("https://kiro.dev"));
        assert!(is_allowed_external_url("http://127.0.0.1:4319/docs"));
        assert!(is_allowed_external_url("  https://example.com/a?b=1#c  "));

        assert!(!is_allowed_external_url(""));
        assert!(!is_allowed_external_url("   "));
        assert!(!is_allowed_external_url("file:///etc/passwd"));
        assert!(!is_allowed_external_url("javascript:alert(1)"));
        assert!(!is_allowed_external_url(
            "data:text/html,<script>alert(1)</script>"
        ));
        assert!(!is_allowed_external_url("smb://fileserver/share"));
        assert!(!is_allowed_external_url("ftp://example.com/file"));
        assert!(!is_allowed_external_url("mailto:user@example.com"));
        assert!(!is_allowed_external_url("not a url"));
    }

    #[test]
    fn server_info_and_settings_serialize_in_camel_case_without_token() {
        let info = DesktopServerInfo {
            url: "http://127.0.0.1:4319".to_string(),
            lan_url: Some("http://192.168.1.42:4319".to_string()),
            lan_access: true,
            lan_urls: vec!["http://192.168.1.42:4319".to_string()],
            port: 4319,
        };
        let val = serde_json::to_value(&info).unwrap();
        let obj = val.as_object().unwrap();
        assert_eq!(
            obj.get("url"),
            Some(&serde_json::json!("http://127.0.0.1:4319"))
        );
        assert_eq!(
            obj.get("lanUrl"),
            Some(&serde_json::json!("http://192.168.1.42:4319"))
        );
        assert_eq!(obj.get("lanAccess"), Some(&serde_json::json!(true)));
        assert_eq!(obj.get("port"), Some(&serde_json::json!(4319)));
        assert!(!obj.contains_key("token"));
        assert!(!obj.contains_key("lanToken"));

        let snap = DesktopSettingsSnapshot {
            lan_access: false,
            lan_port: 4319,
            lan_urls: vec![],
            open_at_login: true,
            can_set_open_at_login: true,
            app_version: "1.1.0".to_string(),
        };
        let snap_val = serde_json::to_value(&snap).unwrap();
        assert_eq!(snap_val["lanAccess"], false);
        assert_eq!(snap_val["lanPort"], 4319);
        assert_eq!(snap_val["openAtLogin"], true);
        assert_eq!(snap_val["canSetOpenAtLogin"], true);
        assert_eq!(snap_val["appVersion"], "1.1.0");
    }
}
