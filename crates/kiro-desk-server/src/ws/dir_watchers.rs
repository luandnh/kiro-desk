//! Non-recursive, debounced directory watchers backed by `notify`,
//! matching `server/src/ws/dirWatchers.ts`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use kiro_desk_core::confined_file::{confine_to_root, real_confine_to_root};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Ceiling on watches per connection so a client cannot exhaust file descriptors.
pub const MAX_WATCHES: usize = 64;

/// Computes which relative paths to add and remove to transition from `current` to `next`.
pub fn diff_watch_set<'a>(
    current: impl IntoIterator<Item = &'a str>,
    next: &[String],
) -> (Vec<String>, Vec<String>) {
    let have: HashSet<&str> = current.into_iter().collect();
    let mut want_order = Vec::new();
    let mut want_set: HashSet<&str> = HashSet::new();
    for p in next.iter().take(MAX_WATCHES) {
        if want_set.insert(p.as_str()) {
            want_order.push(p.clone());
        }
    }

    let add = want_order
        .into_iter()
        .filter(|p| !have.contains(p.as_str()))
        .collect();
    let remove = have
        .into_iter()
        .filter(|p| !want_set.contains(*p))
        .map(str::to_string)
        .collect();
    (add, remove)
}

struct WatchedEntry {
    _watcher: RecommendedWatcher,
    debounce_task: JoinHandle<()>,
}

impl Drop for WatchedEntry {
    fn drop(&mut self) {
        self.debounce_task.abort();
    }
}

/// Connection-scoped directory watcher set. Drops all OS watches when closed or dropped.
pub struct DirWatchers {
    open: HashMap<String, WatchedEntry>,
    on_change: mpsc::UnboundedSender<String>,
    debounce: Duration,
    closed: bool,
}

impl DirWatchers {
    pub fn new(on_change: mpsc::UnboundedSender<String>, debounce: Duration) -> Self {
        Self {
            open: HashMap::new(),
            on_change,
            debounce,
            closed: false,
        }
    }

    /// Synchronizes watched paths to `paths` (relative to `cwd`, strictly confined to
    /// `cwd` lexically and `file_root` past symlinks).
    pub fn sync(&mut self, paths: &[String], cwd: &std::path::Path, file_root: &std::path::Path) {
        if self.closed {
            return;
        }
        let current_keys: Vec<String> = self.open.keys().cloned().collect();
        let (add, remove) = diff_watch_set(current_keys.iter().map(String::as_str), paths);

        for rel in remove {
            self.open.remove(&rel);
        }

        for rel in add {
            if let Some(target) = resolve_watch_target(cwd, file_root, &rel) {
                self.start_watch(rel, target);
            }
        }
    }

    fn start_watch(&mut self, relative: String, target: PathBuf) {
        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<()>();
        let out_tx = self.on_change.clone();
        let rel_for_task = relative.clone();
        let debounce = self.debounce;

        let debounce_task = tokio::spawn(async move {
            while raw_rx.recv().await.is_some() {
                // Coalesce burst events until quiet for `debounce`.
                loop {
                    tokio::select! {
                        biased;
                        more = raw_rx.recv() => {
                            if more.is_none() {
                                return;
                            }
                        }
                        _ = tokio::time::sleep(debounce) => {
                            break;
                        }
                    }
                }
                if out_tx.send(rel_for_task.clone()).is_err() {
                    return;
                }
            }
        });

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res
                && !matches!(event.kind, EventKind::Access(_))
            {
                let _ = raw_tx.send(());
            }
        });

        let mut watcher = match watcher_res {
            Ok(w) => w,
            Err(_) => {
                debounce_task.abort();
                return;
            }
        };

        if watcher.watch(&target, RecursiveMode::NonRecursive).is_err() {
            debounce_task.abort();
            return;
        }

        self.open.insert(
            relative,
            WatchedEntry {
                _watcher: watcher,
                debounce_task,
            },
        );
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.open.clear();
    }

    pub fn watching(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.open.keys().cloned().collect();
        keys.sort();
        keys
    }
}

/// Resolves `relative` inside `cwd` lexically and inside `file_root` past symlinks,
/// requiring an existing directory.
fn resolve_watch_target(
    cwd: &std::path::Path,
    file_root: &std::path::Path,
    relative: &str,
) -> Option<PathBuf> {
    let clean = relative.trim_start_matches('/');
    let lexical = confine_to_root(cwd, clean)?;
    let real = real_confine_to_root(file_root, &lexical)?;
    if std::fs::metadata(&real).is_ok_and(|m| m.is_dir()) {
        Some(real)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_watch_set_caps_at_max_and_computes_delta() {
        let current = ["a", "b"];
        let next = vec!["b".to_string(), "c".to_string(), "c".to_string()];
        let (add, remove) = diff_watch_set(current, &next);
        assert_eq!(add, vec!["c".to_string()]);
        assert_eq!(remove, vec!["a".to_string()]);

        let many: Vec<String> = (0..100).map(|i| format!("dir-{i}")).collect();
        let (add_many, _) = diff_watch_set(std::iter::empty::<&str>(), &many);
        assert_eq!(add_many.len(), MAX_WATCHES);
    }
}
