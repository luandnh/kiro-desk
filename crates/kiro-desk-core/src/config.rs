use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use rand::RngCore;
use serde_json::{Map, Value};
use tracing::warn;

use crate::paths::{
    atomic_write_private, config_file_path_with, data_dir_path_with, home_dir, lexical_resolve_cwd,
};

/// Recognised config.json keys so typos are reported rather than silently ignored.
pub const KNOWN_KEYS: &[&str] = &[
    "host",
    "port",
    "token",
    "kiroBin",
    "kiroSessionsDir",
    "defaultCwd",
    "maxLiveSessions",
    "defaultAgent",
    "fileRoot",
    "maxUploadBytes",
];

pub const DEFAULT_HOST: &str = "0.0.0.0";
pub const DEFAULT_PORT: u16 = 4319;
pub const DEFAULT_KIRO_BIN: &str = "kiro-cli";
pub const DEFAULT_MAX_LIVE_SESSIONS: usize = 6;
pub const DEFAULT_AGENT: &str = "kiro-desk";
pub const DEFAULT_FILE_ROOT: &str = "/";
pub const DEFAULT_MAX_UPLOAD_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub host: String,
    pub port: u16,
    /// Shared secret for login. Empty disables auth (dev only).
    pub token: String,
    pub kiro_bin: String,
    pub default_cwd: PathBuf,
    pub max_live_sessions: usize,
    pub default_agent: String,
    /// Filesystem root the file endpoints are confined to. Defaults to `/`.
    pub file_root: PathBuf,
    /// kiro's session store (`~/.kiro/sessions`).
    pub kiro_sessions_dir: PathBuf,
    /// Where `kiro-desk.db` lives (`~/.kiro-desk` or `$KIRO_DESK_DATA_DIR`).
    pub kiro_desk_data_dir: PathBuf,
    pub web_dist: PathBuf,
    pub max_upload_bytes: u64,
    pub config_file: PathBuf,
}

impl Config {
    /// Loads configuration from process environment variables and `~/.config/kiro-desk/config.json`.
    pub fn load() -> Self {
        let home = home_dir();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        Self::load_with(|name| std::env::var(name).ok(), &home, &cwd)
    }

    /// Testable loader accepting a custom environment lookup, home directory, and working directory.
    pub fn load_with<F>(mut env_get: F, home: &Path, current_dir: &Path) -> Self
    where
        F: FnMut(&str) -> Option<String>,
    {
        let xdg = env_get("XDG_CONFIG_HOME");
        let config_file = config_file_path_with(xdg.as_deref(), home);
        let data_dir_env = env_get("KIRO_DESK_DATA_DIR");
        let kiro_desk_data_dir = data_dir_path_with(data_dir_env.as_deref(), home);

        let file_cfg = load_config_file(&config_file);

        let host = pick_string(
            env_get("KIRO_DESK_HOST").as_deref(),
            file_cfg.get("host"),
            DEFAULT_HOST,
        );
        let port = pick_int(
            env_get("KIRO_DESK_PORT").as_deref(),
            file_cfg.get("port"),
            i64::from(DEFAULT_PORT),
        )
        .clamp(0, i64::from(u16::MAX)) as u16;
        let token = pick_string(
            env_get("KIRO_DESK_TOKEN").as_deref(),
            file_cfg.get("token"),
            "",
        );
        let raw_kiro_bin = pick_string(
            env_get("KIRO_DESK_KIRO_BIN").as_deref(),
            file_cfg.get("kiroBin"),
            DEFAULT_KIRO_BIN,
        );
        let kiro_bin = resolve_kiro_bin(&raw_kiro_bin, home, env_get("PATH").as_deref());

        let default_cwd_str = pick_string(
            None,
            file_cfg.get("defaultCwd"),
            &current_dir.to_string_lossy(),
        );
        let default_cwd = PathBuf::from(default_cwd_str);

        let max_live_sessions = pick_int(
            None,
            file_cfg.get("maxLiveSessions"),
            DEFAULT_MAX_LIVE_SESSIONS as i64,
        )
        .max(1) as usize;

        let default_agent = pick_string(None, file_cfg.get("defaultAgent"), DEFAULT_AGENT);

        let file_root_raw = pick_string(
            env_get("KIRO_DESK_FILE_ROOT").as_deref(),
            file_cfg.get("fileRoot"),
            DEFAULT_FILE_ROOT,
        );
        let file_root = lexical_resolve_cwd(Path::new(&file_root_raw));

        let default_sessions = home.join(".kiro").join("sessions");
        let kiro_sessions_raw = pick_string(
            env_get("KIRO_DESK_KIRO_SESSIONS_DIR").as_deref(),
            file_cfg.get("kiroSessionsDir"),
            &default_sessions.to_string_lossy(),
        );
        let kiro_sessions_dir = lexical_resolve_cwd(Path::new(&kiro_sessions_raw));

        let web_dist = match env_get("KIRO_DESK_WEB_DIST") {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => default_web_dist(current_dir),
        };

        let max_upload_bytes = pick_int(
            None,
            file_cfg.get("maxUploadBytes"),
            DEFAULT_MAX_UPLOAD_BYTES as i64,
        )
        .max(0) as u64;

        Self {
            host,
            port,
            token,
            kiro_bin,
            default_cwd,
            max_live_sessions,
            default_agent,
            file_root,
            kiro_sessions_dir,
            kiro_desk_data_dir,
            web_dist,
            max_upload_bytes,
            config_file,
        }
    }

    pub fn auth_enabled(&self) -> bool {
        !self.token.is_empty()
    }
}

fn default_web_dist(current_dir: &Path) -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let bundled = dir.join("web");
        if bundled.exists() {
            return bundled;
        }
    }
    current_dir.join("web").join("dist")
}

/// Parses config-file text into settings, reporting warnings rather than failing:
/// a broken file must never stop the server starting.
pub fn parse_config_doc<F>(raw: &str, mut on_warn: F) -> Map<String, Value>
where
    F: FnMut(&str, Option<Value>),
{
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            on_warn(
                "config: invalid JSON, ignoring the file entirely",
                Some(Value::String(err.to_string())),
            );
            return Map::new();
        }
    };
    let Some(obj) = parsed.as_object() else {
        on_warn("config: expected a JSON object, ignoring", None);
        return Map::new();
    };
    let known: HashSet<&str> = KNOWN_KEYS.iter().copied().collect();
    let unknown: Vec<Value> = obj
        .keys()
        .filter(|k| !known.contains(k.as_str()))
        .map(|k| Value::String(k.clone()))
        .collect();
    if !unknown.is_empty() {
        on_warn(
            "config: ignoring unrecognised keys",
            Some(Value::Array(unknown)),
        );
    }
    obj.clone()
}

/// Loads `file` with warnings sent to `tracing::warn!`.
pub fn load_config_file(file: &Path) -> Map<String, Value> {
    load_config_file_with_warn(file, |msg, detail| match detail {
        Some(d) => warn!(file = %file.display(), detail = %d, "{msg}"),
        None => warn!(file = %file.display(), "{msg}"),
    })
}

/// Loads `file` with a custom warning callback (useful for testing).
pub fn load_config_file_with_warn<F>(file: &Path, mut on_warn: F) -> Map<String, Value>
where
    F: FnMut(&str, Option<Value>),
{
    let raw = match std::fs::read_to_string(file) {
        Ok(s) => s,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Map::new(),
        Err(err) => {
            on_warn(
                "config: unreadable, falling back to defaults",
                Some(Value::String(err.to_string())),
            );
            return Map::new();
        }
    };

    let obj = parse_config_doc(&raw, &mut on_warn);

    // A token in a world-readable file is a shared secret worth flagging.
    if let Some(Value::String(tok)) = obj.get("token")
        && !tok.is_empty()
    {
        check_token_file_permissions(file, &mut on_warn);
    }

    obj
}

#[cfg(unix)]
fn check_token_file_permissions<F>(file: &Path, on_warn: &mut F)
where
    F: FnMut(&str, Option<Value>),
{
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(file) {
        let mode = meta.permissions().mode() & 0o077;
        if mode != 0 {
            on_warn(
                "config: holds a token but is readable by others; chmod 600 it",
                None,
            );
        }
    }
}

#[cfg(not(unix))]
fn check_token_file_permissions<F>(_file: &Path, _on_warn: &mut F)
where
    F: FnMut(&str, Option<Value>),
{
}

/// Env wins, then the config file, then the built-in default.
pub fn pick_string(from_env: Option<&str>, from_file: Option<&Value>, fallback: &str) -> String {
    if let Some(s) = from_env
        && !s.is_empty()
    {
        return s.to_string();
    }
    if let Some(Value::String(s)) = from_file
        && !s.is_empty()
    {
        return s.clone();
    }
    fallback.to_string()
}

/// As [`pick_string`], but the file may legitimately hold a JSON number or a string.
pub fn pick_int(from_env: Option<&str>, from_file: Option<&Value>, fallback: i64) -> i64 {
    if let Some(s) = from_env
        && !s.is_empty()
        && let Ok(n) = s.trim().parse::<i64>()
    {
        return n;
    }
    if let Some(val) = from_file {
        match val {
            Value::Number(num) => {
                if let Some(i) = num.as_i64() {
                    return i;
                }
                if let Some(u) = num.as_u64()
                    && u <= i64::MAX as u64
                {
                    return u as i64;
                }
                if let Some(f) = num.as_f64()
                    && f.is_finite()
                {
                    return f as i64;
                }
            }
            Value::String(s) => {
                if let Ok(n) = s.trim().parse::<i64>() {
                    return n;
                }
            }
            _ => {}
        }
    }
    fallback
}

/// Resolves `kiro-cli` to an absolute path when possible, checking explicit paths, `PATH`,
/// and standard user/homebrew locations (matching `server/src/config.ts`).
pub fn resolve_kiro_bin(explicit: &str, home: &Path, path_env: Option<&str>) -> String {
    if explicit.contains('/') && Path::new(explicit).exists() {
        return explicit.to_string();
    }

    if let Some(path_var) = path_env {
        for dir in std::env::split_paths(path_var) {
            let candidate = dir.join(explicit);
            if is_executable_file(&candidate) {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }

    let candidates = [
        home.join(".toolbox").join("bin").join(explicit),
        home.join(".local").join("bin").join(explicit),
        PathBuf::from("/usr/local/bin").join(explicit),
        PathBuf::from("/opt/homebrew/bin").join(explicit),
    ];
    for candidate in candidates {
        if candidate.exists() {
            return candidate.to_string_lossy().into_owned();
        }
    }

    explicit.to_string()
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

/// Reads the raw settings object from `file`, preserving any keys unknown to the caller.
pub fn read_settings(file: &Path) -> Map<String, Value> {
    let Ok(raw) = std::fs::read_to_string(file) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Merges `changes` into `file` without disturbing unknown keys, writing atomically with `0600`
/// permissions on Unix (matching `server/src/cli/settings.ts`).
pub fn update_settings(file: &Path, changes: &Map<String, Value>) -> io::Result<()> {
    let mut merged = read_settings(file);
    for (k, v) in changes {
        merged.insert(k.clone(), v.clone());
    }
    let mut json = serde_json::to_string_pretty(&Value::Object(merged))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    json.push('\n');
    atomic_write_private(file, json.as_bytes())
}

/// Generates a 24-byte random hex token (48 lowercase hex characters), matching
/// `crypto.randomBytes(24).toString('hex')`.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn parse_config_doc_reports_invalid_json_non_object_and_unknown_keys() {
        let mut warnings = Vec::new();
        let empty = parse_config_doc("{bad", |msg, _| warnings.push(msg.to_string()));
        assert!(empty.is_empty());
        assert_eq!(
            warnings,
            vec!["config: invalid JSON, ignoring the file entirely"]
        );

        warnings.clear();
        let empty = parse_config_doc("[1, 2]", |msg, _| warnings.push(msg.to_string()));
        assert!(empty.is_empty());
        assert_eq!(warnings, vec!["config: expected a JSON object, ignoring"]);

        warnings.clear();
        let mut detail_val = None;
        let parsed = parse_config_doc(r#"{"port": 8080, "bogusKey": true}"#, |msg, detail| {
            warnings.push(msg.to_string());
            detail_val = detail;
        });
        assert_eq!(parsed.get("port"), Some(&json!(8080)));
        assert_eq!(warnings, vec!["config: ignoring unrecognised keys"]);
        assert_eq!(detail_val, Some(json!(["bogusKey"])));
    }

    #[test]
    fn env_overrides_file_overrides_defaults() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        let cfg_file = home.join(".config").join("kiro-desk").join("config.json");
        let mut initial = Map::new();
        initial.insert("host".into(), json!("127.0.0.1"));
        initial.insert("port".into(), json!(5555));
        initial.insert("token".into(), json!("file-secret"));
        initial.insert("maxLiveSessions".into(), json!(12));
        initial.insert("defaultAgent".into(), json!("custom-agent"));
        initial.insert("maxUploadBytes".into(), json!("2048"));
        update_settings(&cfg_file, &initial).unwrap();

        let cfg = Config::load_with(
            |name| match name {
                "KIRO_DESK_PORT" => Some("7777".to_string()),
                "KIRO_DESK_TOKEN" => Some("env-secret".to_string()),
                "KIRO_DESK_DATA_DIR" => Some(home.join("custom-data").to_string_lossy().into()),
                "KIRO_DESK_FILE_ROOT" => Some(home.join("file-root").to_string_lossy().into()),
                "KIRO_DESK_KIRO_SESSIONS_DIR" => {
                    Some(home.join("custom-sessions").to_string_lossy().into())
                }
                _ => None,
            },
            home,
            home,
        );

        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 7777);
        assert_eq!(cfg.token, "env-secret");
        assert_eq!(cfg.max_live_sessions, 12);
        assert_eq!(cfg.default_agent, "custom-agent");
        assert_eq!(cfg.max_upload_bytes, 2048);
        assert_eq!(cfg.kiro_desk_data_dir, home.join("custom-data"));
        assert_eq!(cfg.file_root, home.join("file-root"));
        assert_eq!(cfg.kiro_sessions_dir, home.join("custom-sessions"));
        assert!(cfg.auth_enabled());
    }

    #[test]
    fn warns_on_world_readable_token_and_update_settings_enforces_0600() {
        let dir = tempdir().unwrap();
        let cfg_file = dir.path().join("config.json");
        std::fs::write(&cfg_file, r#"{"token": "secret-123", "custom": "keep"}"#).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cfg_file, std::fs::Permissions::from_mode(0o644)).unwrap();
            let mut warnings = Vec::new();
            let _ = load_config_file_with_warn(&cfg_file, |msg, _| warnings.push(msg.to_string()));
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("readable by others; chmod 600 it"))
            );
        }

        let mut changes = Map::new();
        changes.insert("token".into(), json!("rotated-secret"));
        update_settings(&cfg_file, &changes).unwrap();

        let reloaded = read_settings(&cfg_file);
        assert_eq!(reloaded.get("token"), Some(&json!("rotated-secret")));
        assert_eq!(reloaded.get("custom"), Some(&json!("keep")));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&cfg_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            let mut warnings = Vec::new();
            let _ = load_config_file_with_warn(&cfg_file, |msg, _| warnings.push(msg.to_string()));
            assert!(
                !warnings.iter().any(|w| w.contains("readable by others")),
                "unexpected warning after 0600 save: {warnings:?}"
            );
        }
    }

    #[test]
    fn generate_token_produces_48_hex_chars() {
        let t1 = generate_token();
        let t2 = generate_token();
        assert_eq!(t1.len(), 48);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t1, t2);
    }
}
