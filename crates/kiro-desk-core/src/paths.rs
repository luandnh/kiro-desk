use std::path::{Component, Path, PathBuf};

/// Returns the current user's home directory.
pub fn home_dir() -> PathBuf {
    dirs::home_dir()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn trimmed_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// `$XDG_CONFIG_HOME/kiro-desk/config.json`, else `~/.config/kiro-desk/config.json`.
pub fn config_file_path() -> PathBuf {
    let xdg = trimmed_env("XDG_CONFIG_HOME");
    config_file_path_with(xdg.as_deref(), &home_dir())
}

/// Testable helper for [`config_file_path`].
pub fn config_file_path_with(xdg_config_home: Option<&str>, home: &Path) -> PathBuf {
    let base = match xdg_config_home {
        Some(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => home.join(".config"),
    };
    base.join("kiro-desk").join("config.json")
}

/// Where `kiro-desk.db` lives: `$KIRO_DESK_DATA_DIR`, else `~/.kiro-desk`.
pub fn data_dir_path() -> PathBuf {
    let env_dir = trimmed_env("KIRO_DESK_DATA_DIR");
    data_dir_path_with(env_dir.as_deref(), &home_dir())
}

/// Testable helper for [`data_dir_path`].
pub fn data_dir_path_with(env_dir: Option<&str>, home: &Path) -> PathBuf {
    match env_dir {
        Some(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => home.join(".kiro-desk"),
    }
}

/// Lexically normalizes a path without touching the filesystem (resolving `.` and `..`).
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut has_root = false;

    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str());
            }
            Component::RootDir => {
                out.push(comp.as_os_str());
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if let Some(Component::Normal(_)) = out.components().next_back() {
                    out.pop();
                } else if !has_root {
                    out.push(comp.as_os_str());
                }
            }
            Component::Normal(part) => {
                out.push(part);
            }
        }
    }

    if out.as_os_str().is_empty() {
        if has_root {
            PathBuf::from(std::path::MAIN_SEPARATOR_STR)
        } else {
            PathBuf::from(".")
        }
    } else {
        out
    }
}

/// Resolves `input` against `base` lexically, matching Node's `path.resolve(base, input)`.
/// If `input` is absolute, `base` is ignored; if `base` itself is relative, it is first
/// anchored to the current working directory.
pub fn lexical_resolve(base: &Path, input: &Path) -> PathBuf {
    let combined = if input.is_absolute() {
        input.to_path_buf()
    } else if base.is_absolute() {
        base.join(input)
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(base)
            .join(input)
    };
    lexical_normalize(&combined)
}

/// Resolves a single path against the current working directory if relative, then normalizes.
pub fn lexical_resolve_cwd(path: &Path) -> PathBuf {
    if path.is_absolute() {
        lexical_normalize(path)
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        lexical_normalize(&cwd.join(path))
    }
}

/// A session id names files, so restrict it to characters that cannot traverse.
pub fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A chat id comes from the client and names a directory, so restrict it the same way.
pub fn is_valid_chat_id(id: Option<&str>) -> bool {
    id.is_some_and(is_valid_session_id)
}

/// Restricts a file or directory to `mode` on Unix platforms (best-effort if absent).
#[cfg(unix)]
pub fn restrict_mode(target: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(target)?;
    if (meta.permissions().mode() & 0o777) != mode {
        std::fs::set_permissions(target, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn restrict_mode(_target: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Atomically writes `bytes` to `target` via a same-directory temp file, enforcing `0600`
/// permissions on Unix.
pub fn atomic_write_private(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let suffix: u64 = rand::random();
    let file_name = target.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let tmp_name = format!(".{file_name}.{}.{suffix:016x}.tmp", std::process::id());
    let tmp = target.with_file_name(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        restrict_mode(&tmp, 0o600)?;
        std::fs::rename(&tmp, target)?;
        restrict_mode(target, 0o600)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_and_data_paths_respect_env_overrides() {
        let home = Path::new("/Users/tester");
        assert_eq!(
            config_file_path_with(None, home),
            PathBuf::from("/Users/tester/.config/kiro-desk/config.json")
        );
        assert_eq!(
            config_file_path_with(Some("   "), home),
            PathBuf::from("/Users/tester/.config/kiro-desk/config.json")
        );
        assert_eq!(
            config_file_path_with(Some("/custom/xdg"), home),
            PathBuf::from("/custom/xdg/kiro-desk/config.json")
        );

        assert_eq!(
            data_dir_path_with(None, home),
            PathBuf::from("/Users/tester/.kiro-desk")
        );
        assert_eq!(
            data_dir_path_with(Some(""), home),
            PathBuf::from("/Users/tester/.kiro-desk")
        );
        assert_eq!(
            data_dir_path_with(Some("/var/lib/kiro-desk"), home),
            PathBuf::from("/var/lib/kiro-desk")
        );
    }

    #[test]
    fn session_and_chat_id_validation() {
        assert!(is_valid_session_id("abc-123_456.xyz"));
        assert!(is_valid_chat_id(Some("chat_01")));
        assert!(!is_valid_chat_id(None));
        assert!(!is_valid_session_id(""));
        assert!(!is_valid_session_id("."));
        assert!(!is_valid_session_id(".."));
        assert!(!is_valid_session_id("foo..bar"));
        assert!(!is_valid_session_id("a/b"));
        assert!(!is_valid_session_id("a\\b"));
        assert!(!is_valid_session_id("has space"));
    }

    #[test]
    fn lexical_normalize_handles_dot_and_dotdot() {
        assert_eq!(
            lexical_normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(
            lexical_normalize(Path::new("/a/../../b")),
            PathBuf::from("/b")
        );
        assert_eq!(lexical_normalize(Path::new("/")), PathBuf::from("/"));
    }
}
