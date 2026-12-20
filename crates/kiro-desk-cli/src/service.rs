//! User service management (`kiro-desk service install|uninstall|status`).
//!
//! Supports systemd user units on Linux (matching `server/src/cli/service.ts`)
//! and LaunchAgent plists on macOS.

use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::{Command, Stdio};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const SYSTEMD_SERVICE_NAME: &str = "kiro-desk.service";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const LAUNCHD_LABEL: &str = "com.kiro-desk.server";

/// Path to the user systemd unit file (`$XDG_CONFIG_HOME/systemd/user/kiro-desk.service`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn systemd_unit_path(xdg_config_home: Option<&str>, home: &Path) -> PathBuf {
    let base = match xdg_config_home {
        Some(v) if !v.trim().is_empty() => PathBuf::from(v.trim()),
        _ => home.join(".config"),
    };
    base.join("systemd").join("user").join(SYSTEMD_SERVICE_NAME)
}

/// Renders the systemd user unit file for the Rust `kiro-desk` binary.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn render_systemd_unit(exe_path: &Path, working_dir: &Path) -> String {
    format!(
        "[Unit]\n\
Description=Kiro Desk (kiro-cli web client)\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
WorkingDirectory={}\n\
ExecStart={} start\n\
Restart=on-failure\n\
RestartSec=3\n\
\n\
[Install]\n\
WantedBy=default.target\n",
        working_dir.display(),
        exe_path.display()
    )
}

/// Path to the macOS user LaunchAgent plist.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn launchd_plist_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCHD_LABEL}.plist"))
}

/// Escapes special XML characters for plist `<string>` values.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Renders the macOS launchd LaunchAgent plist for the Rust `kiro-desk` binary.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn render_launchd_plist(exe_path: &Path, working_dir: &Path, log_dir: &Path) -> String {
    let exe = xml_escape(&exe_path.to_string_lossy());
    let cwd = xml_escape(&working_dir.to_string_lossy());
    let out_log = xml_escape(&log_dir.join("kiro-desk.out.log").to_string_lossy());
    let err_log = xml_escape(&log_dir.join("kiro-desk.err.log").to_string_lossy());

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>{LAUNCHD_LABEL}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{exe}</string>\n\
    <string>start</string>\n\
  </array>\n\
  <key>WorkingDirectory</key>\n\
  <string>{cwd}</string>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
  <key>KeepAlive</key>\n\
  <dict>\n\
    <key>SuccessfulExit</key>\n\
    <false/>\n\
  </dict>\n\
  <key>StandardOutPath</key>\n\
  <string>{out_log}</string>\n\
  <key>StandardErrorPath</key>\n\
  <string>{err_log}</string>\n\
</dict>\n\
</plist>\n"
    )
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use kiro_desk_core::paths::home_dir;

    fn systemctl(args: &[&str], quiet: bool) -> i32 {
        let mut cmd = Command::new("systemctl");
        cmd.arg("--user").args(args);
        if quiet {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        cmd.status().ok().and_then(|s| s.code()).unwrap_or(1)
    }

    fn has_user_systemd() -> bool {
        systemctl(&["show-environment"], true) == 0
    }

    pub fn install() -> i32 {
        if !has_user_systemd() {
            eprintln!(
                "kiro-desk: no user systemd here. Run Kiro Desk with `kiro-desk`, or start it from your own init system."
            );
            return 1;
        }
        let home = home_dir();
        let xdg = std::env::var("XDG_CONFIG_HOME").ok();
        let unit = systemd_unit_path(xdg.as_deref(), &home);
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("kiro-desk"));

        if let Some(parent) = unit.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            eprintln!("kiro-desk: failed to create {}: {err}", parent.display());
            return 1;
        }
        let content = render_systemd_unit(&exe, &home);
        if let Err(err) = std::fs::write(&unit, content) {
            eprintln!("kiro-desk: failed to write {}: {err}", unit.display());
            return 1;
        }
        println!("wrote {}", unit.display());

        let user = std::env::var("USER").unwrap_or_default();
        if !user.is_empty() {
            let linger_ok = Command::new("loginctl")
                .args(["enable-linger", &user])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !linger_ok {
                eprintln!(
                    "! could not enable linger; the service may stop at logout. Run: sudo loginctl enable-linger {user}"
                );
            }
        }

        systemctl(&["daemon-reload"], false);
        if systemctl(&["enable", "--now", SYSTEMD_SERVICE_NAME], false) != 0 {
            eprintln!(
                "! could not start the service. Check: systemctl --user status {SYSTEMD_SERVICE_NAME}"
            );
            return 1;
        }
        println!("kiro-desk is running as a systemd user service");
        0
    }

    pub fn uninstall() -> i32 {
        if !has_user_systemd() {
            eprintln!("kiro-desk: no user systemd here; nothing to remove.");
            return 1;
        }
        systemctl(&["disable", "--now", SYSTEMD_SERVICE_NAME], true);
        let home = home_dir();
        let xdg = std::env::var("XDG_CONFIG_HOME").ok();
        let unit = systemd_unit_path(xdg.as_deref(), &home);
        if unit.exists() {
            if let Err(err) = std::fs::remove_file(&unit) {
                eprintln!("kiro-desk: failed to remove {}: {err}", unit.display());
                return 1;
            }
            println!("removed {}", unit.display());
        }
        systemctl(&["daemon-reload"], true);
        println!("service removed; your sessions and settings are untouched");
        0
    }

    pub fn status() -> i32 {
        if !has_user_systemd() {
            println!("no user systemd here; Kiro Desk is not running as a service");
            return 0;
        }
        systemctl(&["status", "--no-pager", SYSTEMD_SERVICE_NAME], false)
    }

    pub fn active() -> bool {
        systemctl(&["is-active", "--quiet", SYSTEMD_SERVICE_NAME], true) == 0
    }

    pub fn restart() -> bool {
        systemctl(&["restart", SYSTEMD_SERVICE_NAME], true) == 0
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use kiro_desk_core::paths::{data_dir_path, home_dir};

    fn gui_domain() -> Option<String> {
        let out = Command::new("id").arg("-u").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!uid.is_empty()).then(|| format!("gui/{uid}"))
    }

    fn launchctl(args: &[&str], quiet: bool) -> i32 {
        let mut cmd = Command::new("launchctl");
        cmd.args(args);
        if quiet {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        cmd.status().ok().and_then(|s| s.code()).unwrap_or(1)
    }

    pub fn install() -> i32 {
        let home = home_dir();
        let plist = launchd_plist_path(&home);
        let log_dir = data_dir_path().join("logs");
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("kiro-desk"));

        if let Some(parent) = plist.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            eprintln!("kiro-desk: failed to create {}: {err}", parent.display());
            return 1;
        }
        if let Err(err) = std::fs::create_dir_all(&log_dir) {
            eprintln!("kiro-desk: failed to create {}: {err}", log_dir.display());
            return 1;
        }

        let content = render_launchd_plist(&exe, &home, &log_dir);
        if let Err(err) = std::fs::write(&plist, content) {
            eprintln!("kiro-desk: failed to write {}: {err}", plist.display());
            return 1;
        }
        println!("wrote {}", plist.display());

        let plist_str = plist.to_string_lossy().into_owned();
        let started = if let Some(domain) = gui_domain() {
            let _ = launchctl(&["bootout", &domain, &plist_str], true);
            launchctl(&["bootstrap", &domain, &plist_str], false) == 0
        } else {
            launchctl(&["load", "-w", &plist_str], false) == 0
        };

        if !started {
            eprintln!(
                "! could not load the launchd service. Check: launchctl list {LAUNCHD_LABEL}"
            );
            return 1;
        }
        println!("kiro-desk is running as a macOS LaunchAgent ({LAUNCHD_LABEL})");
        0
    }

    pub fn uninstall() -> i32 {
        let home = home_dir();
        let plist = launchd_plist_path(&home);
        let plist_str = plist.to_string_lossy().into_owned();
        if let Some(domain) = gui_domain() {
            let _ = launchctl(&["bootout", &domain, &plist_str], true);
        } else {
            let _ = launchctl(&["unload", "-w", &plist_str], true);
        }
        if plist.exists() {
            if let Err(err) = std::fs::remove_file(&plist) {
                eprintln!("kiro-desk: failed to remove {}: {err}", plist.display());
                return 1;
            }
            println!("removed {}", plist.display());
        }
        println!("service removed; your sessions and settings are untouched");
        0
    }

    pub fn status() -> i32 {
        if let Some(domain) = gui_domain() {
            let target = format!("{domain}/{LAUNCHD_LABEL}");
            let code = launchctl(&["print", &target], false);
            if code == 0 {
                return 0;
            }
        }
        println!("Kiro Desk launchd service ({LAUNCHD_LABEL}) is not loaded");
        0
    }

    pub fn active() -> bool {
        if let Some(domain) = gui_domain() {
            let target = format!("{domain}/{LAUNCHD_LABEL}");
            return launchctl(&["print", &target], true) == 0;
        }
        launchctl(&["list", LAUNCHD_LABEL], true) == 0
    }

    pub fn restart() -> bool {
        if let Some(domain) = gui_domain() {
            let target = format!("{domain}/{LAUNCHD_LABEL}");
            return launchctl(&["kickstart", "-k", &target], true) == 0;
        }
        false
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    pub fn install() -> i32 {
        eprintln!(
            "kiro-desk: service management is supported on Linux (systemd) and macOS (launchd)."
        );
        1
    }

    pub fn uninstall() -> i32 {
        eprintln!(
            "kiro-desk: service management is supported on Linux (systemd) and macOS (launchd)."
        );
        1
    }

    pub fn status() -> i32 {
        println!("service management is not supported on this platform");
        0
    }

    pub fn active() -> bool {
        false
    }

    pub fn restart() -> bool {
        false
    }
}

pub fn service_install() -> i32 {
    platform::install()
}

pub fn service_uninstall() -> i32 {
    platform::uninstall()
}

pub fn service_status() -> i32 {
    platform::status()
}

pub fn service_active() -> bool {
    platform::active()
}

pub fn service_restart() -> bool {
    platform::restart()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_unit_path_and_template_generation() {
        let home = Path::new("/home/alice");
        assert_eq!(
            systemd_unit_path(None, home),
            PathBuf::from("/home/alice/.config/systemd/user/kiro-desk.service")
        );
        assert_eq!(
            systemd_unit_path(Some("/custom/xdg"), home),
            PathBuf::from("/custom/xdg/systemd/user/kiro-desk.service")
        );

        let unit = render_systemd_unit(Path::new("/usr/local/bin/kiro-desk"), home);
        assert!(unit.contains("Description=Kiro Desk (kiro-cli web client)"));
        assert!(unit.contains("WorkingDirectory=/home/alice"));
        assert!(unit.contains("ExecStart=/usr/local/bin/kiro-desk start"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn launchd_plist_path_and_template_generation_with_xml_escaping() {
        let home = Path::new("/Users/alice");
        assert_eq!(
            launchd_plist_path(home),
            PathBuf::from("/Users/alice/Library/LaunchAgents/com.kiro-desk.server.plist")
        );

        let exe = Path::new("/Applications/Kiro & Desk/kiro-desk");
        let cwd = Path::new("/Users/alice/Work <1>");
        let logs = Path::new("/Users/alice/.kiro-desk/logs");
        let plist = render_launchd_plist(exe, cwd, logs);

        assert!(plist.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(plist.contains("<string>com.kiro-desk.server</string>"));
        assert!(plist.contains("<string>/Applications/Kiro &amp; Desk/kiro-desk</string>"));
        assert!(plist.contains("<string>start</string>"));
        assert!(plist.contains("<string>/Users/alice/Work &lt;1&gt;</string>"));
        assert!(plist.contains("<string>/Users/alice/.kiro-desk/logs/kiro-desk.out.log</string>"));
        assert!(plist.contains("<string>/Users/alice/.kiro-desk/logs/kiro-desk.err.log</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
    }
}
