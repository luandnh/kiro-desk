use std::collections::BTreeSet;
use std::io;
use std::net::IpAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::atomic_write_private;

pub const DEFAULT_LAN_PORT: u16 = 4319;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettings {
    pub lan_access: bool,
    pub lan_port: u16,
    pub open_at_login: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            lan_access: false,
            lan_port: DEFAULT_LAN_PORT,
            open_at_login: false,
        }
    }
}

fn normalize_port_value(raw: Option<&Value>) -> u16 {
    match raw {
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64()
                && (1..=65535).contains(&u)
            {
                return u as u16;
            }
            if let Some(f) = n.as_f64()
                && f.is_finite()
                && f.fract() == 0.0
                && (1.0..=65535.0).contains(&f)
            {
                return f as u16;
            }
            DEFAULT_LAN_PORT
        }
        _ => DEFAULT_LAN_PORT,
    }
}

fn normalize_settings(settings: &DesktopSettings) -> DesktopSettings {
    DesktopSettings {
        lan_access: settings.lan_access,
        lan_port: if settings.lan_port >= 1 {
            settings.lan_port
        } else {
            DEFAULT_LAN_PORT
        },
        open_at_login: settings.open_at_login,
    }
}

/// Loads desktop settings from `file_path`, falling back to defaults on missing, unreadable,
/// or malformed files, and normalizing invalid ports/types.
pub fn load_desktop_settings(file_path: &Path) -> DesktopSettings {
    let raw = match std::fs::read_to_string(file_path) {
        Ok(s) => s,
        Err(_) => return DesktopSettings::default(),
    };
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return DesktopSettings::default(),
    };
    let Some(obj) = parsed.as_object() else {
        return DesktopSettings::default();
    };
    DesktopSettings {
        lan_access: obj.get("lanAccess") == Some(&Value::Bool(true)),
        lan_port: normalize_port_value(obj.get("lanPort")),
        open_at_login: obj.get("openAtLogin") == Some(&Value::Bool(true)),
    }
}

/// Persists desktop settings atomically with `0600` permissions on Unix.
pub fn save_desktop_settings(file_path: &Path, settings: &DesktopSettings) -> io::Result<()> {
    let normalized = normalize_settings(settings);
    let mut json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    json.push('\n');
    atomic_write_private(file_path, json.as_bytes())
}

/// Pure network-interface entry used for deterministic LAN URL resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterfaceAddr {
    pub ip: IpAddr,
    pub internal: bool,
}

/// Returns deduplicated, sorted `http://<ipv4>:<port>` URLs for non-internal,
/// non-link-local IPv4 addresses, matching `desktop/src/desktopSettings.ts`.
pub fn resolve_lan_urls_from_addrs(addrs: &[NetworkInterfaceAddr], port: u16) -> Vec<String> {
    if port == 0 {
        return Vec::new();
    }
    let mut urls = BTreeSet::new();
    for entry in addrs {
        if entry.internal {
            continue;
        }
        let IpAddr::V4(v4) = entry.ip else {
            continue;
        };
        if v4.is_loopback() || v4.is_link_local() {
            continue;
        }
        urls.insert(format!("http://{v4}:{port}"));
    }
    urls.into_iter().collect()
}

/// Discovers LAN URLs from the host's live network interfaces.
pub fn discover_lan_urls(port: u16) -> Vec<String> {
    if port == 0 {
        return Vec::new();
    }
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let addrs: Vec<NetworkInterfaceAddr> = ifaces
        .into_iter()
        .map(|iface| NetworkInterfaceAddr {
            ip: iface.addr.ip(),
            internal: iface.is_loopback(),
        })
        .collect();
    resolve_lan_urls_from_addrs(&addrs, port)
}

pub fn supports_open_at_login() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use tempfile::tempdir;

    #[test]
    fn defaults_on_missing_or_invalid_files_and_normalizes_ports() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("nonexistent.json");
        assert_eq!(load_desktop_settings(&missing), DesktopSettings::default());

        let invalid = dir.path().join("invalid.json");
        std::fs::write(&invalid, "{broken").unwrap();
        assert_eq!(load_desktop_settings(&invalid), DesktopSettings::default());

        std::fs::write(
            &invalid,
            r#"{"lanAccess": true, "lanPort": 99999, "openAtLogin": "yes"}"#,
        )
        .unwrap();
        assert_eq!(
            load_desktop_settings(&invalid),
            DesktopSettings {
                lan_access: true,
                lan_port: 4319,
                open_at_login: false,
            }
        );

        std::fs::write(&invalid, r#"{"lanAccess": false, "lanPort": 0}"#).unwrap();
        assert_eq!(load_desktop_settings(&invalid).lan_port, 4319);
    }

    #[test]
    fn round_trips_settings_with_0600_permissions() {
        let dir = tempdir().unwrap();
        let settings_file = dir.path().join("nested").join("desktop-settings.json");
        let input = DesktopSettings {
            lan_access: true,
            lan_port: 8443,
            open_at_login: true,
        };
        save_desktop_settings(&settings_file, &input).unwrap();
        assert_eq!(load_desktop_settings(&settings_file), input);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&settings_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn resolves_deduplicated_sorted_non_internal_ipv4_lan_urls() {
        let addrs = vec![
            NetworkInterfaceAddr {
                ip: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                internal: true,
            },
            NetworkInterfaceAddr {
                ip: IpAddr::V6(Ipv6Addr::LOCALHOST),
                internal: true,
            },
            NetworkInterfaceAddr {
                ip: IpAddr::V6("fe80::1".parse().unwrap()),
                internal: false,
            },
            NetworkInterfaceAddr {
                ip: IpAddr::V4(Ipv4Addr::new(169, 254, 10, 2)),
                internal: false,
            },
            NetworkInterfaceAddr {
                ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
                internal: false,
            },
            NetworkInterfaceAddr {
                ip: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
                internal: false,
            },
            NetworkInterfaceAddr {
                ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
                internal: false,
            },
        ];

        assert_eq!(
            resolve_lan_urls_from_addrs(&addrs, 4319),
            vec!["http://10.0.0.5:4319", "http://192.168.1.42:4319"]
        );
        assert!(resolve_lan_urls_from_addrs(&addrs, 0).is_empty());
    }
}
