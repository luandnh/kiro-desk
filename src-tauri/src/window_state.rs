//! Persists and restores desktop window bounds in `<dataDir>/window-state.json` (`0600`)
//! and clamps saved coordinates to visible monitor work areas.

use std::io;
use std::path::Path;

use kiro_desk_core::paths::atomic_write_private;
use serde::{Deserialize, Serialize};

pub const MIN_WINDOW_WIDTH: u32 = 900;
pub const MIN_WINDOW_HEIGHT: u32 = 600;
pub const DEFAULT_WINDOW_WIDTH: u32 = 1280;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 840;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowBounds {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayArea {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn overlap_on_display(x: i32, y: i32, width: u32, height: u32, display: DisplayArea) -> bool {
    let x = i64::from(x);
    let y = i64::from(y);
    let width = i64::from(width);
    let height = i64::from(height);
    let dx = i64::from(display.x);
    let dy = i64::from(display.y);
    let dw = i64::from(display.width);
    let dh = i64::from(display.height);

    let left = x.max(dx);
    let right = (x + width).min(dx + dw);
    let top = y.max(dy);
    let bottom = (y + height).min(dy + dh);
    let visible_w = right - left;
    let visible_h = bottom - top;
    let titlebar_reachable = y >= dy && y < dy + dh - 40;
    visible_w >= 100 && visible_h >= 60 && titlebar_reachable
}

/// Enforces minimum window dimensions and ensures saved coordinates remain visible on at
/// least one connected display; otherwise recenters on the primary display.
pub fn clamp_window_bounds(saved: Option<&WindowBounds>, displays: &[DisplayArea]) -> WindowBounds {
    let raw_w = saved
        .map(|s| s.width)
        .filter(|&w| w > 0)
        .unwrap_or(DEFAULT_WINDOW_WIDTH);
    let raw_h = saved
        .map(|s| s.height)
        .filter(|&h| h > 0)
        .unwrap_or(DEFAULT_WINDOW_HEIGHT);

    let mut width = raw_w.max(MIN_WINDOW_WIDTH);
    let mut height = raw_h.max(MIN_WINDOW_HEIGHT);
    let maximized = saved.is_some_and(|s| s.maximized);
    let saved_pos = saved.and_then(|s| s.x.zip(s.y));

    if displays.is_empty() {
        return match saved_pos {
            Some((x, y)) => WindowBounds {
                x: Some(x),
                y: Some(y),
                width,
                height,
                maximized,
            },
            None => WindowBounds {
                x: None,
                y: None,
                width,
                height,
                maximized,
            },
        };
    }

    if let Some((x, y)) = saved_pos
        && let Some(matched) = displays
            .iter()
            .copied()
            .find(|d| overlap_on_display(x, y, width, height, *d))
    {
        width = width.min(matched.width);
        height = height.min(matched.height);
        return WindowBounds {
            x: Some(x),
            y: Some(y),
            width,
            height,
            maximized,
        };
    }

    let primary = displays[0];
    width = width.min(primary.width);
    height = height.min(primary.height);
    let offset_x = primary.width.saturating_sub(width) / 2;
    let offset_y = primary.height.saturating_sub(height) / 2;
    WindowBounds {
        x: Some(primary.x.saturating_add(offset_x as i32)),
        y: Some(primary.y.saturating_add(offset_y as i32)),
        width,
        height,
        maximized,
    }
}

/// Loads saved window bounds from `file_path`, returning `None` on missing or invalid JSON.
pub fn load_window_state(file_path: &Path) -> Option<WindowBounds> {
    let raw = std::fs::read_to_string(file_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let obj = val.as_object()?;
    let x = obj.get("x").and_then(|v| v.as_i64()).map(|n| n as i32);
    let y = obj.get("y").and_then(|v| v.as_i64()).map(|n| n as i32);
    let width = obj
        .get("width")
        .and_then(|v| v.as_u64())
        .map(|n| n as u32)
        .unwrap_or(0);
    let height = obj
        .get("height")
        .and_then(|v| v.as_u64())
        .map(|n| n as u32)
        .unwrap_or(0);
    let maximized = obj.get("maximized") == Some(&serde_json::Value::Bool(true));
    Some(WindowBounds {
        x,
        y,
        width,
        height,
        maximized,
    })
}

/// Atomically persists window bounds with `0600` permissions on Unix.
pub fn save_window_state(file_path: &Path, bounds: &WindowBounds) -> io::Result<()> {
    let mut json = serde_json::to_string_pretty(bounds)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    json.push('\n');
    atomic_write_private(file_path, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn clamps_minimum_size_and_recenters_offscreen_window() {
        let primary = DisplayArea {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };

        // Defaults when no saved state exists.
        let fresh = clamp_window_bounds(None, &[primary]);
        assert_eq!(fresh.width, DEFAULT_WINDOW_WIDTH);
        assert_eq!(fresh.height, DEFAULT_WINDOW_HEIGHT);
        assert_eq!(fresh.x, Some(320));
        assert_eq!(fresh.y, Some(120));
        assert!(!fresh.maximized);

        // Offscreen saved coordinates recenter on primary, enforcing min dimensions.
        let offscreen = WindowBounds {
            x: Some(4000),
            y: Some(2000),
            width: 400,
            height: 300,
            maximized: true,
        };
        let clamped = clamp_window_bounds(Some(&offscreen), &[primary]);
        assert_eq!(clamped.width, MIN_WINDOW_WIDTH);
        assert_eq!(clamped.height, MIN_WINDOW_HEIGHT);
        assert_eq!(clamped.x, Some(510));
        assert_eq!(clamped.y, Some(240));
        assert!(clamped.maximized);
    }

    #[test]
    fn preserves_visible_secondary_monitor_position_and_fits_small_display() {
        let displays = [
            DisplayArea {
                x: 0,
                y: 0,
                width: 1440,
                height: 900,
            },
            DisplayArea {
                x: 1440,
                y: 0,
                width: 1200,
                height: 800,
            },
        ];

        let on_second = WindowBounds {
            x: Some(1500),
            y: Some(80),
            width: 1300,
            height: 900,
            maximized: false,
        };
        let clamped = clamp_window_bounds(Some(&on_second), &displays);
        assert_eq!(clamped.x, Some(1500));
        assert_eq!(clamped.y, Some(80));
        assert_eq!(clamped.width, 1200);
        assert_eq!(clamped.height, 800);
    }

    #[test]
    fn round_trips_window_state_with_0600_permissions() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join("window-state.json");
        assert_eq!(load_window_state(&path), None);

        let state = WindowBounds {
            x: Some(120),
            y: Some(64),
            width: 1360,
            height: 860,
            maximized: true,
        };
        save_window_state(&path, &state).unwrap();
        assert_eq!(load_window_state(&path), Some(state));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        std::fs::write(&path, "{broken").unwrap();
        assert_eq!(load_window_state(&path), None);
    }
}
