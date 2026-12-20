//! Login shell environment resolution on macOS/Linux so GUI-launched desktop apps
//! inherit `PATH` (e.g. `~/.toolbox/bin`, `/opt/homebrew/bin`, nvm) for `kiro-cli` and `git`.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ENV_SENTINEL: &str = "__KIRO_DESK_ENV_START__";
const SHELL_TIMEOUT: Duration = Duration::from_secs(3);

/// Parses NUL-delimited `KEY=VALUE\0...` output from `env -0`, ignoring malformed entries
/// and stripping any shell startup banner preceding `ENV_SENTINEL\0`.
pub fn parse_env_zero(raw: &str) -> HashMap<String, String> {
    let mut parsed = HashMap::new();
    if raw.is_empty() {
        return parsed;
    }

    let marker = format!("{ENV_SENTINEL}\0");
    let payload = match raw.find(&marker) {
        Some(idx) => &raw[idx + marker.len()..],
        None => raw,
    };

    for entry in payload.split('\0') {
        if entry.is_empty() {
            continue;
        }
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        if key.is_empty() || key.chars().any(char::is_whitespace) {
            continue;
        }
        parsed.insert(key.to_string(), value.to_string());
    }
    parsed
}

/// Resolves the user's login shell environment on macOS/Linux, merging it over the current
/// process environment. Falls back safely to the current environment on Windows or error.
pub fn resolve_login_shell_env() -> HashMap<String, String> {
    let base: HashMap<String, String> = std::env::vars().collect();
    resolve_login_shell_env_with(base)
}

fn resolve_login_shell_env_with(mut base: HashMap<String, String>) -> HashMap<String, String> {
    if cfg!(windows) {
        return base;
    }

    let shell = base
        .get("SHELL")
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".to_string()
            } else {
                "/bin/sh".to_string()
            }
        });

    let script = format!("printf '{ENV_SENTINEL}\\0'; env -0");
    let Ok(mut child) = Command::new(&shell)
        .args(["-ilc", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .envs(&base)
        .spawn()
    else {
        return base;
    };

    // Read stdout on a short helper thread so a blocking login shell cannot hang startup.
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + SHELL_TIMEOUT;
    let exited = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let Some(status) = exited else {
        return base;
    };
    if !status.success() {
        return base;
    }

    let Ok(bytes) = reader.join() else {
        return base;
    };
    let raw = String::from_utf8_lossy(&bytes);
    for (k, v) in parse_env_zero(&raw) {
        base.insert(k, v);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_env_zero_extracts_pairs_after_sentinel_and_ignores_malformed() {
        let raw = format!(
            "Welcome to zsh!\n{ENV_SENTINEL}\0PATH=/opt/homebrew/bin:/usr/bin\0EMPTY=\0MULTI=a=b\nline2\0BAD KEY=1\0NO_EQUALS\0=LEADING_EQ\0HOME=/Users/dev\0"
        );
        let env = parse_env_zero(&raw);
        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(env.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(env.get("MULTI").map(String::as_str), Some("a=b\nline2"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/Users/dev"));
        assert!(!env.contains_key("BAD KEY"));
        assert!(!env.contains_key("NO_EQUALS"));
        assert!(!env.contains_key(""));
    }

    #[test]
    fn parse_env_zero_handles_plain_and_empty_inputs() {
        assert!(parse_env_zero("").is_empty());
        let env = parse_env_zero("FOO=bar\0BAZ=qux\0");
        assert_eq!(env.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(env.get("BAZ").map(String::as_str), Some("qux"));
    }
}
