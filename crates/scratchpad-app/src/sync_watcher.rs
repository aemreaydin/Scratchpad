use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use scratchpad_storage::sync::is_ignored_vault_entry;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Event-driven cross-platform vault directory watcher (`ReadDirectoryChangesW` on Windows,
/// `FSEvents` on macOS, `inotify` on Linux) filtering out `.scratchpad/.tmp/` and OS junk.
pub struct VaultWatcher {
    watcher: RecommendedWatcher,
    watched_dir: PathBuf,
}

impl VaultWatcher {
    pub fn start(vault_dir: &Path, on_dirty: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let canonical_root =
            std::fs::canonicalize(vault_dir).unwrap_or_else(|_| vault_dir.to_path_buf());
        let root_key = normalize_watch_path(&canonical_root);
        let fallback_key = normalize_watch_path(vault_dir);
        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            match res {
                Ok(ev) => {
                    if is_relevant_event(&root_key, &fallback_key, &ev) {
                        on_dirty();
                    }
                }
                // Trigger a rescan if the OS watcher dropped events (e.g. buffer overflow).
                Err(_) => {
                    on_dirty();
                }
            }
        })
        .map_err(|e| format!("failed to create vault watcher: {e}"))?;

        watcher
            .watch(vault_dir, RecursiveMode::Recursive)
            .map_err(|e| format!("failed to watch vault directory: {e}"))?;

        Ok(Self {
            watcher,
            watched_dir: vault_dir.to_path_buf(),
        })
    }

    pub fn retarget(
        &mut self,
        new_vault_dir: &Path,
        on_dirty: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        if self.watched_dir == new_vault_dir {
            return Ok(());
        }
        let replacement = Self::start(new_vault_dir, on_dirty)?;
        let _ = self.watcher.unwatch(&self.watched_dir);
        *self = replacement;
        Ok(())
    }
}

fn normalize_watch_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let unified = stripped.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if cfg!(any(windows, target_os = "macos")) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn strip_watch_prefix<'a>(
    root_key: &str,
    fallback_key: &str,
    path_key: &'a str,
) -> Option<&'a str> {
    for prefix in [root_key, fallback_key] {
        if prefix.is_empty() {
            continue;
        }
        if let Some(rest) = path_key.strip_prefix(prefix) {
            if rest.is_empty() {
                return Some("");
            }
            if let Some(rel) = rest.strip_prefix('/') {
                return Some(rel);
            }
        }
    }
    None
}

fn is_relevant_event(root_key: &str, fallback_key: &str, event: &Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    if event.paths.is_empty() {
        return true;
    }
    event
        .paths
        .iter()
        .any(|p| is_relevant_path_keys(root_key, fallback_key, p))
}

fn is_relevant_path_keys(root_key: &str, fallback_key: &str, path: &Path) -> bool {
    let key = normalize_watch_path(path);
    let Some(rel) = strip_watch_prefix(root_key, fallback_key, &key) else {
        // Unknown prefix (e.g., symlinked alias): still ignore obvious tmp/git/OS junk segments.
        return !key.split('/').any(is_ignored_vault_entry);
    };
    if rel.is_empty() {
        return true;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.iter().any(|seg| is_ignored_vault_entry(seg)) {
        return false;
    }
    match parts.as_slice() {
        // Top-level files (e.g. notes.md)
        [file] => file.to_ascii_lowercase().ends_with(".md"),
        // .scratchpad/tabs.json or .scratchpad/settings.json
        [meta, file] if meta.eq_ignore_ascii_case(".scratchpad") => {
            file.eq_ignore_ascii_case("tabs.json") || file.eq_ignore_ascii_case("settings.json")
        }
        // .scratchpad/themes/<theme>
        [meta, themes, _file]
            if meta.eq_ignore_ascii_case(".scratchpad")
                && themes.eq_ignore_ascii_case("themes") =>
        {
            true
        }
        _ => false,
    }
}

#[cfg(test)]
fn is_relevant_path(vault_dir: &Path, path: &Path) -> bool {
    let key = normalize_watch_path(vault_dir);
    is_relevant_path_keys(&key, &key, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_path_filter_ignores_tmp_and_git_noise() {
        let root = Path::new("/vault");
        assert!(!is_relevant_path(
            root,
            &root.join(".scratchpad/.tmp/a.tmp")
        ));
        assert!(!is_relevant_path(root, &root.join(".git/index.lock")));
        assert!(!is_relevant_path(root, &root.join(".DS_Store")));
        assert!(!is_relevant_path(root, &root.join("nested/other.md")));
        assert!(is_relevant_path(root, &root.join("Notes.md")));
        assert!(is_relevant_path(root, &root.join(".scratchpad/tabs.json")));
        assert!(is_relevant_path(
            root,
            &root.join(".scratchpad/themes/a.ghostty")
        ));
    }
}
