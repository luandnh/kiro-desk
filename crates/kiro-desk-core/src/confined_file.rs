use std::ffi::OsStr;
use std::fs::{FileType, Metadata};
use std::path::{Path, PathBuf};

use crate::paths::{lexical_resolve, lexical_resolve_cwd};

/// Whether `target` resolves to `root` or below it. Lexical only: ignores symlinks.
pub fn is_within_root(root: &Path, target: &Path) -> bool {
    let norm_root = lexical_resolve_cwd(root);
    let norm_target = lexical_resolve_cwd(target);
    if norm_root.parent().is_none() {
        // Filesystem root (e.g. `/` on Unix or `C:\` on Windows)
        return norm_target.starts_with(&norm_root);
    }
    norm_target == norm_root || norm_target.starts_with(&norm_root)
}

/// Resolves `input` under `root`, or `None` if it escapes lexically.
/// See [`real_confine_to_root`] for symlink-safe confinement.
pub fn confine_to_root(root: &Path, input: impl AsRef<Path>) -> Option<PathBuf> {
    let norm_root = lexical_resolve_cwd(root);
    let resolved = lexical_resolve(&norm_root, input.as_ref());
    if is_within_root(&norm_root, &resolved) {
        Some(resolved)
    } else {
        None
    }
}

fn resolve_real_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| lexical_resolve_cwd(root))
}

/// Confinement that survives symlinks: canonicalizes both sides first.
/// Returns `None` if `abs_path` escapes `root` or does not exist.
pub fn real_confine_to_root(root: &Path, abs_path: &Path) -> Option<PathBuf> {
    let real_target = std::fs::canonicalize(abs_path).ok()?;
    let real_root = resolve_real_root(root);
    if is_within_root(&real_root, &real_target) {
        Some(real_target)
    } else {
        None
    }
}

/// Like [`real_confine_to_root`] for a path that may not exist yet: the nearest existing
/// ancestor is resolved past symlinks and must stay inside `root`.
pub fn real_confine_ancestor(root: &Path, abs_path: &Path) -> bool {
    let mut current = lexical_resolve_cwd(abs_path);
    loop {
        if real_confine_to_root(root, &current).is_some() {
            return true;
        }
        if std::fs::symlink_metadata(&current).is_ok() {
            // Exists on disk, but resolves outside root (or is a broken symlink).
            return false;
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => return false,
        }
    }
}

/// A path resolved inside its roots, with the filesystem metadata the route needs anyway.
#[derive(Debug)]
pub struct ConfinedFile {
    pub real: PathBuf,
    pub metadata: Metadata,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfineFailure {
    pub status: u16,
    pub error: String,
}

impl ConfineFailure {
    pub fn new(status: u16, error: impl Into<String>) -> Self {
        Self {
            status,
            error: error.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequireKind {
    File,
    Directory,
}

pub struct ConfineSpec<'a> {
    /// Roots the input must stay inside lexically (blocks `../`).
    pub lexical: &'a [PathBuf],
    /// Roots the symlink-resolved path must stay inside: the real security boundary,
    /// kept separate since a workspace may hold a symlink elsewhere under `fileRoot`.
    pub real: &'a [PathBuf],
    pub require: RequireKind,
    pub escaped: ConfineFailure,
}

/// The file-access sequence every route needs: confine lexically, confine again past
/// symlinks, stat, then check the kind. Matches `server/src/util/confinedFile.ts`.
pub fn resolve_confined<F>(
    input: &str,
    spec: &ConfineSpec<'_>,
    not_found: F,
) -> Result<ConfinedFile, ConfineFailure>
where
    F: Fn() -> ConfineFailure,
{
    let mut target: Option<PathBuf> = None;
    for root in spec.lexical {
        if let Some(t) = confine_to_root(root, input) {
            target = Some(t);
            break;
        }
    }
    let Some(target) = target else {
        return Err(spec.escaped.clone());
    };

    let mut real: Option<PathBuf> = None;
    for root in spec.real {
        if let Some(r) = real_confine_to_root(root, &target) {
            real = Some(r);
            break;
        }
    }
    let Some(real) = real else {
        return Err(not_found());
    };

    let metadata = match std::fs::metadata(&real) {
        Ok(m) => m,
        Err(_) => return Err(not_found()),
    };

    // A directory asked for as a file is a 400; the reverse 404s, matching readdir.
    if spec.require == RequireKind::File && !metadata.is_file() {
        return Err(ConfineFailure::new(400, "Path is not a file"));
    }
    if spec.require == RequireKind::Directory && !metadata.is_dir() {
        return Err(not_found());
    }

    Ok(ConfinedFile { real, metadata })
}

#[derive(Debug)]
pub struct ChatPathResolved {
    pub cwd: PathBuf,
    pub relative: String,
    pub real: PathBuf,
    pub metadata: Metadata,
}

/// A file or directory inside a session's workspace. `RequireKind::File` makes the path
/// mandatory; the tree lists the cwd itself when the path is empty.
///
/// Preserves two separate roots: `lexical = [cwd]` (so `../` cannot leave the workspace)
/// and `real = [file_root]` (so symlinks pointing outside `cwd` but inside `file_root`
/// remain accessible while symlinks escaping `file_root` are rejected).
pub fn resolve_chat_path(
    cwd: &Path,
    file_root: &Path,
    requested_path: Option<&str>,
    require: RequireKind,
) -> Result<ChatPathResolved, ConfineFailure> {
    let relative = requested_path
        .unwrap_or("")
        .trim_start_matches('/')
        .to_string();
    if require == RequireKind::File && relative.is_empty() {
        return Err(ConfineFailure::new(400, "path parameter is required"));
    }

    let lexical = [cwd.to_path_buf()];
    let real = [file_root.to_path_buf()];
    let spec = ConfineSpec {
        lexical: &lexical,
        real: &real,
        require,
        escaped: ConfineFailure::new(400, "Invalid path"),
    };

    let resolved = resolve_confined(&relative, &spec, || match require {
        RequireKind::File => ConfineFailure::new(404, "File not found"),
        RequireKind::Directory => workspace_not_found(cwd),
    })?;

    Ok(ChatPathResolved {
        cwd: cwd.to_path_buf(),
        relative,
        real: resolved.real,
        metadata: resolved.metadata,
    })
}

/// A workspace can be moved or deleted after creation; reports a distinct message when the
/// workspace directory itself is gone.
pub fn workspace_not_found(cwd: &Path) -> ConfineFailure {
    let missing = match std::fs::metadata(cwd) {
        Ok(m) => !m.is_dir(),
        Err(_) => true,
    };
    if missing {
        ConfineFailure::new(
            404,
            format!("Workspace folder no longer exists: {}", cwd.display()),
        )
    } else {
        ConfineFailure::new(404, "Directory not found")
    }
}

/// Roots for paths that arrive absolute: `file_root`, plus `data_dir` so a narrowed
/// `file_root` doesn't hide the user's own uploads.
pub fn absolute_roots(file_root: &Path, data_dir: &Path) -> Vec<PathBuf> {
    vec![file_root.to_path_buf(), data_dir.to_path_buf()]
}

pub fn resolve_absolute_path(
    input: &str,
    file_root: &Path,
    data_dir: &Path,
    require: RequireKind,
) -> Result<ConfinedFile, ConfineFailure> {
    let roots = absolute_roots(file_root, data_dir);
    let spec = ConfineSpec {
        lexical: &roots,
        real: &roots,
        require,
        escaped: ConfineFailure::new(403, "Path outside allowed root"),
    };
    resolve_confined(input, &spec, || ConfineFailure::new(404, "File not found"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirentKind {
    Directory,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirentTarget {
    pub kind: DirentKind,
    pub real: PathBuf,
}

/// Resolves what a directory entry actually is once symlinks are followed.
/// Returns `None` for a symlink escaping `real_roots`, a broken link, or a socket/device.
pub fn classify_dirent(
    parent_real: &Path,
    entry_name: &OsStr,
    file_type: &FileType,
    real_roots: &[PathBuf],
) -> Option<DirentTarget> {
    let absolute = parent_real.join(entry_name);
    if file_type.is_dir() {
        return Some(DirentTarget {
            kind: DirentKind::Directory,
            real: absolute,
        });
    }
    if file_type.is_file() {
        return Some(DirentTarget {
            kind: DirentKind::File,
            real: absolute,
        });
    }
    if !file_type.is_symlink() {
        return None;
    }

    for root in real_roots {
        let Some(real) = real_confine_to_root(root, &absolute) else {
            continue;
        };
        if let Ok(meta) = std::fs::metadata(&real) {
            if meta.is_dir() {
                return Some(DirentTarget {
                    kind: DirentKind::Directory,
                    real,
                });
            }
            if meta.is_file() {
                return Some(DirentTarget {
                    kind: DirentKind::File,
                    real,
                });
            }
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn two_root_confinement_allows_valid_file_and_blocks_dotdot_escape() {
        let sandbox = tempdir().unwrap();
        let file_root = sandbox.path().join("root");
        let cwd = file_root.join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        let inside = cwd.join("hello.txt");
        std::fs::write(&inside, "hi").unwrap();
        let sibling = file_root.join("sibling.txt");
        std::fs::write(&sibling, "sibling").unwrap();

        // Valid file inside cwd
        let ok = resolve_chat_path(&cwd, &file_root, Some("hello.txt"), RequireKind::File).unwrap();
        assert_eq!(ok.real, std::fs::canonicalize(&inside).unwrap());
        assert_eq!(ok.relative, "hello.txt");

        // Leading slashes stripped (matches Node)
        let ok_slash =
            resolve_chat_path(&cwd, &file_root, Some("/hello.txt"), RequireKind::File).unwrap();
        assert_eq!(ok_slash.real, ok.real);

        // `../` traversal outside cwd is lexically rejected even though sibling is inside file_root
        let err = resolve_chat_path(&cwd, &file_root, Some("../sibling.txt"), RequireKind::File)
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.error, "Invalid path");

        // Asking for a directory as a file returns 400
        let subdir = cwd.join("sub");
        std::fs::create_dir_all(&subdir).unwrap();
        let dir_as_file =
            resolve_chat_path(&cwd, &file_root, Some("sub"), RequireKind::File).unwrap_err();
        assert_eq!(dir_as_file.status, 400);
        assert_eq!(dir_as_file.error, "Path is not a file");

        // Empty path for file returns 400; for directory returns cwd itself
        let empty_file =
            resolve_chat_path(&cwd, &file_root, Some(""), RequireKind::File).unwrap_err();
        assert_eq!(empty_file.status, 400);
        let root_dir = resolve_chat_path(&cwd, &file_root, None, RequireKind::Directory).unwrap();
        assert_eq!(root_dir.real, std::fs::canonicalize(&cwd).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_inside_file_root_allowed_but_symlink_outside_file_root_rejected() {
        use std::os::unix::fs::symlink;

        let sandbox = tempdir().unwrap();
        let file_root = sandbox.path().join("allowed-root");
        let cwd = file_root.join("workspace");
        let shared = file_root.join("shared");
        let outside = sandbox.path().join("outside");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let shared_file = shared.join("lib.rs");
        std::fs::write(&shared_file, "// shared").unwrap();
        let secret_file = outside.join("secret.txt");
        std::fs::write(&secret_file, "top-secret").unwrap();

        // Symlink inside cwd pointing outside cwd but INSIDE file_root -> ALLOWED
        let ok_link = cwd.join("link-in-root.rs");
        symlink(&shared_file, &ok_link).unwrap();

        let resolved =
            resolve_chat_path(&cwd, &file_root, Some("link-in-root.rs"), RequireKind::File)
                .unwrap();
        assert_eq!(resolved.real, std::fs::canonicalize(&shared_file).unwrap());

        // Symlink inside cwd pointing OUTSIDE file_root -> REJECTED (404)
        let bad_link = cwd.join("escape.txt");
        symlink(&secret_file, &bad_link).unwrap();

        let err =
            resolve_chat_path(&cwd, &file_root, Some("escape.txt"), RequireKind::File).unwrap_err();
        assert_eq!(err.status, 404);
        assert_eq!(err.error, "File not found");

        // classify_dirent follows the same rule
        let entries: Vec<_> = std::fs::read_dir(&cwd)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        let mut names_classified = Vec::new();
        for e in entries {
            if let Some(target) = classify_dirent(
                &std::fs::canonicalize(&cwd).unwrap(),
                &e.file_name(),
                &e.file_type().unwrap(),
                std::slice::from_ref(&file_root),
            ) {
                names_classified.push((e.file_name().to_string_lossy().into_owned(), target.kind));
            }
        }
        assert_eq!(
            names_classified,
            vec![("link-in-root.rs".to_string(), DirentKind::File)]
        );
    }

    #[test]
    fn is_within_root_rejects_sibling_prefix_collision() {
        assert!(!is_within_root(
            Path::new("/tmp/project"),
            Path::new("/tmp/project-other/file.txt")
        ));
        assert!(is_within_root(
            Path::new("/tmp/project"),
            Path::new("/tmp/project")
        ));
        assert!(is_within_root(
            Path::new("/tmp/project"),
            Path::new("/tmp/project/sub/file.txt")
        ));
        assert!(is_within_root(Path::new("/"), Path::new("/etc/hosts")));
    }

    #[cfg(unix)]
    #[test]
    fn real_confine_ancestor_handles_new_files_and_symlink_escapes() {
        use std::os::unix::fs::symlink;

        let sandbox = tempdir().unwrap();
        let root = sandbox.path().join("root");
        let outside = sandbox.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Nonexistent nested path inside root -> allowed
        assert!(real_confine_ancestor(
            &root,
            &root.join("a").join("b").join("new.txt")
        ));

        // Nonexistent path outside root -> rejected
        assert!(!real_confine_ancestor(&root, &outside.join("new.txt")));

        // Nonexistent child under a symlink that escapes root -> rejected
        let escape_dir = root.join("escape-dir");
        symlink(&outside, &escape_dir).unwrap();
        assert!(!real_confine_ancestor(&root, &escape_dir.join("new.txt")));

        // Broken symlink inside root -> rejected
        let broken = root.join("broken-link");
        symlink(outside.join("nonexistent"), &broken).unwrap();
        assert!(!real_confine_ancestor(&root, &broken));
    }

    #[test]
    fn resolve_absolute_path_allows_file_root_and_data_dir_only() {
        let sandbox = tempdir().unwrap();
        let file_root = sandbox.path().join("files");
        let data_dir = sandbox.path().join("data");
        let other = sandbox.path().join("other");
        std::fs::create_dir_all(&file_root).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        let upload = data_dir.join("upload.bin");
        std::fs::write(&upload, b"abc").unwrap();
        let forbidden = other.join("nope.txt");
        std::fs::write(&forbidden, b"xyz").unwrap();

        let ok = resolve_absolute_path(
            &upload.to_string_lossy(),
            &file_root,
            &data_dir,
            RequireKind::File,
        )
        .unwrap();
        assert_eq!(ok.real, std::fs::canonicalize(&upload).unwrap());

        let err = resolve_absolute_path(
            &forbidden.to_string_lossy(),
            &file_root,
            &data_dir,
            RequireKind::File,
        )
        .unwrap_err();
        assert_eq!(err.status, 403);
        assert_eq!(err.error, "Path outside allowed root");
    }
}
