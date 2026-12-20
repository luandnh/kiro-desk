//! System tray / macOS menu bar icon, live status tooltip, and context menu.

use std::sync::Arc;

use kiro_desk_core::desktop_settings::supports_open_at_login;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

use crate::{
    DesktopRuntime, confirm_and_quit, navigate_to, open_settings_in_window, show_main_window,
};

pub const TRAY_ID: &str = "kiro-desk-tray";

const MENU_STATUS: &str = "tray-status";
const MENU_LAN: &str = "tray-lan";
const MENU_SHOW: &str = "tray-show";
const MENU_NEW_CHAT: &str = "tray-new-chat";
const MENU_ACTIVITY: &str = "tray-activity";
const MENU_SETTINGS: &str = "tray-settings";
const MENU_LAUNCH_AT_LOGIN: &str = "tray-launch-at-login";
const MENU_QUIT: &str = "tray-quit";

#[cfg(target_os = "macos")]
const TRAY_ICON_BYTES: &[u8] = include_bytes!("../icons/trayTemplate.png");

#[cfg(not(target_os = "macos"))]
const TRAY_ICON_BYTES: &[u8] = include_bytes!("../icons/32x32.png");

/// Formats the tray status label, matching `formatTrayStatus` in `desktop/src/trayAndMenu.ts`.
pub fn format_tray_status(running_count: usize, waiting_count: usize) -> String {
    if waiting_count > 0 {
        format!("Needs input ({waiting_count})")
    } else if running_count > 0 {
        format!("Running ({running_count})")
    } else {
        "Idle".to_string()
    }
}

/// Snapshot of tray presentation fields.
#[derive(Debug, Clone, Default)]
pub struct TrayViewState {
    pub running_count: usize,
    pub waiting_count: usize,
    pub open_at_login: bool,
    pub lan_urls: Vec<String>,
}

fn build_tray_menu(app: &AppHandle, view: &TrayViewState) -> tauri::Result<Menu<Wry>> {
    let status = format_tray_status(view.running_count, view.waiting_count);
    let menu = Menu::new(app)?;

    let status_item = MenuItem::with_id(
        app,
        MENU_STATUS,
        format!("Status: {status}"),
        false,
        None::<&str>,
    )?;
    menu.append(&status_item)?;

    if let Some(first_lan) = view.lan_urls.first() {
        let lan_item = MenuItem::with_id(
            app,
            MENU_LAN,
            format!("LAN: {first_lan}"),
            false,
            None::<&str>,
        )?;
        menu.append(&lan_item)?;
    }

    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        MENU_SHOW,
        "Show Kiro Desk",
        true,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        MENU_NEW_CHAT,
        "New Chat",
        true,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        MENU_ACTIVITY,
        "Activity",
        true,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        MENU_SETTINGS,
        "Settings",
        true,
        None::<&str>,
    )?)?;

    if supports_open_at_login() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        let launch_item = CheckMenuItem::with_id(
            app,
            MENU_LAUNCH_AT_LOGIN,
            "Launch at Login",
            true,
            view.open_at_login,
            None::<&str>,
        )?;
        menu.append(&launch_item)?;
    }

    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        MENU_QUIT,
        "Quit",
        true,
        None::<&str>,
    )?)?;

    Ok(menu)
}

pub fn setup_tray(
    app: &AppHandle,
    runtime: Arc<DesktopRuntime>,
    view: &TrayViewState,
) -> tauri::Result<()> {
    let icon = Image::from_bytes(TRAY_ICON_BYTES)?;
    let menu = build_tray_menu(app, view)?;
    let status = format_tray_status(view.running_count, view.waiting_count);
    let tooltip = format!("Kiro Desk \u{2014} {status}");

    let runtime_menu = Arc::clone(&runtime);
    let builder = TrayIconBuilder::with_id(TRAY_ID);
    #[cfg(target_os = "macos")]
    let builder = builder.icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.icon(icon);

    builder
        .tooltip(tooltip)
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(move |app, event| match event.id().as_ref() {
            MENU_SHOW => show_main_window(app),
            MENU_NEW_CHAT => {
                let app_h = app.clone();
                let rt = Arc::clone(&runtime_menu);
                tauri::async_runtime::spawn(async move {
                    navigate_to(&app_h, &rt, "/new").await;
                });
            }
            MENU_ACTIVITY => {
                let app_h = app.clone();
                let rt = Arc::clone(&runtime_menu);
                tauri::async_runtime::spawn(async move {
                    navigate_to(&app_h, &rt, "/activity").await;
                });
            }
            MENU_SETTINGS => open_settings_in_window(app),
            MENU_LAUNCH_AT_LOGIN => {
                let app_h = app.clone();
                let rt = Arc::clone(&runtime_menu);
                tauri::async_runtime::spawn(async move {
                    let current = rt.settings_snapshot().await.open_at_login;
                    let _ = rt.update_open_at_login(&app_h, !current).await;
                });
            }
            MENU_QUIT => {
                let app_h = app.clone();
                let rt = Arc::clone(&runtime_menu);
                tauri::async_runtime::spawn(async move {
                    confirm_and_quit(app_h, rt).await;
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } if !cfg!(target_os = "macos") => {
                show_main_window(tray.app_handle());
            }
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                show_main_window(tray.app_handle());
            }
            _ => {}
        })
        .build(app)?;
    Ok(())
}

pub fn update_tray(app: &AppHandle, view: &TrayViewState) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let status = format_tray_status(view.running_count, view.waiting_count);
    let _ = tray.set_tooltip(Some(format!("Kiro Desk \u{2014} {status}")));
    if let Ok(menu) = build_tray_menu(app, view) {
        let _ = tray.set_menu(Some(menu));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tray_status_matching_electron_labels() {
        assert_eq!(format_tray_status(0, 0), "Idle");
        assert_eq!(format_tray_status(2, 0), "Running (2)");
        assert_eq!(format_tray_status(2, 1), "Needs input (1)");
        assert_eq!(format_tray_status(0, 3), "Needs input (3)");
    }
}
