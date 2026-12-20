//! Preflight diagnostics (`kiro-desk doctor`), matching `server/src/cli/doctor.ts`.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use kiro_desk_core::config::{Config, read_settings};
use kiro_desk_core::paths::home_dir;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub ok: bool,
    pub fatal: bool,
    pub name: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckDetail {
    pub ok: bool,
    pub detail: String,
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Walks `PATH` without invoking a shell, since `kiro_bin` is user-supplied.
pub fn which(bin: &str, path_env: Option<&str>) -> Option<PathBuf> {
    if bin.is_empty() {
        return None;
    }
    if bin.contains('/') || bin.contains(std::path::MAIN_SEPARATOR) {
        let p = PathBuf::from(bin);
        return is_executable_file(&p).then_some(p);
    }
    let path_var = path_env?;
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(bin);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Extracts the major version from `kiro-cli --version` output, e.g. `3` for `"kiro-cli 3.1.0"`.
pub fn kiro_major(version_output: &str) -> Option<u32> {
    for token in version_output.split(|c: char| !c.is_ascii_digit() && c != '.') {
        let mut parts = token.split('.');
        let (Some(major), Some(minor), Some(patch)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !major.is_empty()
            && !minor.is_empty()
            && !patch.is_empty()
            && major.bytes().all(|b| b.is_ascii_digit())
            && minor.bytes().all(|b| b.is_ascii_digit())
            && patch.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = major.parse::<u32>()
        {
            return Some(n);
        }
    }
    None
}

/// Checks whether the agent file uses the kiro V3 format (no `allowedTools` or `toolsSettings`).
pub fn agent_format(agent_json: &str) -> CheckDetail {
    let Ok(Value::Object(agent)) = serde_json::from_str::<Value>(agent_json) else {
        return CheckDetail {
            ok: false,
            detail: "the agent file is not valid JSON".to_string(),
        };
    };
    let v2_fields: Vec<&str> = ["allowedTools", "toolsSettings"]
        .into_iter()
        .filter(|field| agent.contains_key(*field))
        .collect();
    if v2_fields.is_empty() {
        CheckDetail {
            ok: true,
            detail: "in the kiro V3 format".to_string(),
        }
    } else {
        CheckDetail {
            ok: false,
            detail: format!(
                "has {}, so kiro V3 skips it - delete the file and restart to rewrite it",
                v2_fields.join(" and ")
            ),
        }
    }
}

/// Checks whether `mcpServers["kiro-desk"]` in the agent file resolves to an existing command
/// (and existing script if a legacy `.js` entry is recorded).
pub fn mcp_wiring<F>(agent_json: &str, resolve: F) -> CheckDetail
where
    F: Fn(&str) -> Option<PathBuf>,
{
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(agent_json) else {
        return CheckDetail {
            ok: false,
            detail: "the agent file is not valid JSON".to_string(),
        };
    };
    let server = root
        .get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|m| m.get("kiro-desk"))
        .and_then(Value::as_object);
    let Some(server) = server else {
        return CheckDetail {
            ok: false,
            detail: "not declared in the agent file, so widgets are unavailable".to_string(),
        };
    };

    let command = server.get("command").and_then(Value::as_str).unwrap_or("");
    let args: Vec<&str> = server
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    if resolve(command).is_none() {
        let label = if command.is_empty() {
            "(no command)"
        } else {
            command
        };
        return CheckDetail {
            ok: false,
            detail: format!("{label} not found - widgets are unavailable"),
        };
    }

    if let Some(script) = args.iter().copied().find(|a| a.ends_with(".js")) {
        if !Path::new(script).exists() {
            return CheckDetail {
                ok: false,
                detail: format!(
                    "{script} is gone - delete the agent file and restart to rewrite it"
                ),
            };
        }
        return CheckDetail {
            ok: true,
            detail: script.to_string(),
        };
    }

    let summary = if args.is_empty() {
        command.to_string()
    } else {
        format!("{command} {}", args.join(" "))
    };
    CheckDetail {
        ok: true,
        detail: summary,
    }
}

fn check_dir_writable(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".kiro-desk-doctor-{}.tmp", std::process::id()));
    std::fs::write(&probe, b"")?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Runs all doctor checks against an explicit [`Config`], `home` directory, and `PATH`.
pub fn run_checks(config: &Config, home: &Path, path_env: Option<&str>) -> Vec<Check> {
    let mut out = Vec::new();

    let exe_desc = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "kiro-desk".to_string());
    out.push(Check {
        ok: true,
        fatal: false,
        name: "kiro-desk",
        detail: format!("v{} at {exe_desc}", env!("CARGO_PKG_VERSION")),
    });

    if let Some(kiro) = which(&config.kiro_bin, path_env) {
        let version = Command::new(&kiro)
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "(version unavailable)".to_string());
        let major = kiro_major(&version);
        if major.is_none_or(|m| m >= 3) {
            out.push(Check {
                ok: true,
                fatal: false,
                name: "kiro-cli",
                detail: format!("{version} at {}", kiro.display()),
            });
        } else {
            out.push(Check {
                ok: false,
                fatal: false,
                name: "kiro-cli",
                detail: format!(
                    "{version} at {} - Kiro Desk needs kiro-cli 3.0 or later",
                    kiro.display()
                ),
            });
        }
    } else {
        out.push(Check {
            ok: false,
            fatal: true,
            name: "kiro-cli",
            detail: format!(
                "not found on PATH (looked for \"{}\"). Kiro Desk is a client for it, so nothing works without it.",
                config.kiro_bin
            ),
        });
    }

    let settings_exists = config.config_file.exists();
    let settings = read_settings(&config.config_file);
    let has_token = settings
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.is_empty());
    if settings_exists {
        out.push(Check {
            ok: has_token,
            fatal: false,
            name: "settings",
            detail: if has_token {
                format!("{} (token set)", config.config_file.display())
            } else {
                format!(
                    "{} exists but has no token - auth is DISABLED",
                    config.config_file.display()
                )
            },
        });
    } else {
        out.push(Check {
            ok: false,
            fatal: false,
            name: "settings",
            detail: format!(
                "{} not found; a token is generated on first run",
                config.config_file.display()
            ),
        });
    }

    #[cfg(unix)]
    if settings_exists && let Ok(meta) = std::fs::metadata(&config.config_file) {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        out.push(Check {
            ok: mode == 0o600,
            fatal: false,
            name: "settings mode",
            detail: if mode == 0o600 {
                "0600".to_string()
            } else {
                format!("{mode:03o} - it holds the token; chmod 600 it")
            },
        });
    }

    match check_dir_writable(&config.kiro_desk_data_dir) {
        Ok(()) => {
            let db = config.kiro_desk_data_dir.join("kiro-desk.db");
            let size = std::fs::metadata(&db)
                .map(|m| format!(", kiro-desk.db {} KB", m.len() / 1024))
                .unwrap_or_default();
            out.push(Check {
                ok: true,
                fatal: false,
                name: "data dir",
                detail: format!("{} writable{size}", config.kiro_desk_data_dir.display()),
            });
        }
        Err(err) => {
            out.push(Check {
                ok: false,
                fatal: true,
                name: "data dir",
                detail: format!(
                    "{} is not writable: {err}",
                    config.kiro_desk_data_dir.display()
                ),
            });
        }
    }

    if config.web_dist.exists() {
        out.push(Check {
            ok: true,
            fatal: false,
            name: "web app",
            detail: config.web_dist.display().to_string(),
        });
    } else {
        out.push(Check {
            ok: false,
            fatal: true,
            name: "web app",
            detail: format!(
                "{} not found - the package is incomplete or KIRO_DESK_WEB_DIST is wrong",
                config.web_dist.display()
            ),
        });
    }

    let agent_path = home.join(".kiro").join("agents").join("kiro-desk.json");
    let has_agent = agent_path.exists();
    out.push(Check {
        ok: has_agent,
        fatal: false,
        name: "kiro-desk agent",
        detail: if has_agent {
            agent_path.display().to_string()
        } else {
            format!(
                "{} missing - it is installed on first run",
                agent_path.display()
            )
        },
    });

    if has_agent && let Ok(json) = std::fs::read_to_string(&agent_path) {
        let fmt = agent_format(&json);
        out.push(Check {
            ok: fmt.ok,
            fatal: false,
            name: "agent format",
            detail: fmt.detail,
        });
        let wiring = mcp_wiring(&json, |bin| which(bin, path_env));
        out.push(Check {
            ok: wiring.ok,
            fatal: false,
            name: "kiro-desk mcp",
            detail: wiring.detail,
        });
    }

    out
}

/// Prints the report to `out` and returns `1` if any check failed fatally, else `0`.
pub fn format_report(results: &[Check], out: &mut impl Write) -> io::Result<i32> {
    for c in results {
        let mark = if c.ok {
            "✓"
        } else if c.fatal {
            "✗"
        } else {
            "!"
        };
        writeln!(out, "{mark} {:<15} {}", c.name, c.detail)?;
    }
    let fatal_count = results.iter().filter(|c| !c.ok && c.fatal).count();
    if fatal_count > 0 {
        writeln!(
            out,
            "\n{fatal_count} problem(s) will stop Kiro Desk from working."
        )?;
        Ok(1)
    } else {
        Ok(0)
    }
}

/// Runs `kiro-desk doctor` against the live process environment and prints to stdout.
pub fn run_doctor() -> i32 {
    let config = Config::load();
    let home = home_dir();
    let path_env = std::env::var("PATH").ok();
    let results = run_checks(&config, &home, path_env.as_deref());
    let mut stdout = io::stdout().lock();
    format_report(&results, &mut stdout).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiro_desk_core::config::update_settings;
    use kiro_desk_mcp::agent_file::install_agent_file_with_exe;
    use serde_json::{Map, json};
    use tempfile::tempdir;

    #[test]
    fn kiro_major_parses_semver() {
        assert_eq!(kiro_major("kiro-cli 3.1.0"), Some(3));
        assert_eq!(kiro_major("2.14.9"), Some(2));
        assert_eq!(kiro_major("version 10.0.1-beta"), Some(10));
        assert_eq!(kiro_major("(version unavailable)"), None);
    }

    #[test]
    fn agent_format_rejects_v2_fields_and_invalid_json() {
        assert!(agent_format(r#"{"name":"kiro-desk","tools":["*"]}"#).ok);
        let bad = agent_format(r#"{"name":"kiro-desk","allowedTools":["*"]}"#);
        assert!(!bad.ok);
        assert!(bad.detail.contains("allowedTools"));
        assert!(!agent_format("{not-json").ok);
    }

    #[test]
    fn mcp_wiring_validates_command_and_legacy_js_script() {
        let ok_doc = r#"{"mcpServers":{"kiro-desk":{"command":"kiro-desk","args":["mcp"]}}}"#;
        let res = mcp_wiring(ok_doc, |bin| {
            (bin == "kiro-desk").then(|| PathBuf::from("/usr/local/bin/kiro-desk"))
        });
        assert!(res.ok);
        assert_eq!(res.detail, "kiro-desk mcp");

        let missing_cmd = mcp_wiring(ok_doc, |_| None);
        assert!(!missing_cmd.ok);
        assert!(missing_cmd.detail.contains("not found"));

        let missing_js =
            r#"{"mcpServers":{"kiro-desk":{"command":"node","args":["/nonexistent/mcp.js"]}}}"#;
        let res = mcp_wiring(missing_js, |_| Some(PathBuf::from("/usr/bin/node")));
        assert!(!res.ok);
        assert!(res.detail.contains("is gone"));
    }

    #[cfg(unix)]
    #[test]
    fn doctor_passes_on_healthy_temp_env_and_fails_on_missing_critical_deps() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let bin_dir = dir.path().join("bin");
        let data_dir = dir.path().join("data");
        let web_dist = dir.path().join("web_dist");
        let config_file = dir.path().join("config").join("config.json");

        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&web_dist).unwrap();

        let fake_kiro = bin_dir.join("kiro-cli");
        std::fs::write(&fake_kiro, "#!/bin/sh\necho 'kiro-cli 3.2.0'\n").unwrap();
        std::fs::set_permissions(&fake_kiro, std::fs::Permissions::from_mode(0o755)).unwrap();

        let fake_desk = bin_dir.join("kiro-desk");
        std::fs::write(&fake_desk, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake_desk, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut cfg_map = Map::new();
        cfg_map.insert("token".into(), json!("secret-token"));
        update_settings(&config_file, &cfg_map).unwrap();

        install_agent_file_with_exe(&home, &data_dir, &fake_desk.to_string_lossy()).unwrap();

        let healthy_cfg = Config {
            host: "127.0.0.1".to_string(),
            port: 4319,
            token: "secret-token".to_string(),
            kiro_bin: fake_kiro.to_string_lossy().into_owned(),
            default_cwd: dir.path().to_path_buf(),
            max_live_sessions: 6,
            default_agent: "kiro-desk".to_string(),
            file_root: dir.path().to_path_buf(),
            kiro_sessions_dir: home.join(".kiro").join("sessions"),
            kiro_desk_data_dir: data_dir.clone(),
            web_dist: web_dist.clone(),
            max_upload_bytes: 1024,
            config_file: config_file.clone(),
        };

        let checks = run_checks(&healthy_cfg, &home, Some(&bin_dir.to_string_lossy()));
        let mut buf = Vec::new();
        let code = format_report(&checks, &mut buf).unwrap();
        let report = String::from_utf8(buf).unwrap();
        assert_eq!(code, 0, "expected healthy doctor report, got:\n{report}");
        assert!(checks.iter().all(|c| c.ok), "failed checks: {checks:?}");

        // Missing kiro-cli and missing web_dist must fail fatally with exit code 1.
        let mut broken_cfg = healthy_cfg;
        broken_cfg.kiro_bin = "definitely-missing-kiro-cli".to_string();
        broken_cfg.web_dist = dir.path().join("missing-web-dist");
        let broken_checks = run_checks(&broken_cfg, &home, Some(""));
        let mut broken_buf = Vec::new();
        let broken_code = format_report(&broken_checks, &mut broken_buf).unwrap();
        let broken_report = String::from_utf8(broken_buf).unwrap();
        assert_eq!(broken_code, 1);
        assert!(broken_report.contains("2 problem(s) will stop Kiro Desk from working."));
    }
}
