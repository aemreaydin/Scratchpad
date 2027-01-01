use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use scratchpad_storage::sync::{is_ignored_vault_entry, is_vault_tmp_path};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

/// Event-driven cross-platform vault directory watcher (`ReadDirectoryChangesW` on Windows,
/// `FSEvents` on macOS, `inotify` on Linux) filtering out `.scratchpad/.tmp/` and OS junk.
pub struct VaultWatcher {
    watcher: RecommendedWatcher,
    watched_dir: PathBuf,
}

impl VaultWatcher {
    pub fn start(vault_dir: &Path, wake_tx: Sender<()>) -> Result<Self, String> {
        let root_for_filter = vault_dir.to_path_buf();
        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(ev) = res
                && is_relevant_event(&root_for_filter, &ev)
            {
                let _ = wake_tx.send(());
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

    pub fn retarget(&mut self, new_vault_dir: &Path, wake_tx: Sender<()>) -> Result<(), String> {
        if self.watched_dir == new_vault_dir {
            return Ok(());
        }
        let replacement = Self::start(new_vault_dir, wake_tx)?;
        let _ = self.watcher.unwatch(&self.watched_dir);
        *self = replacement;
        Ok(())
    }

    pub fn watched_dir(&self) -> &Path {
        &self.watched_dir
    }
}

fn is_relevant_event(vault_dir: &Path, event: &Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    if event.paths.is_empty() {
        return true;
    }
    event.paths.iter().any(|p| is_relevant_path(vault_dir, p))
}

fn is_relevant_path(vault_dir: &Path, path: &Path) -> bool {
    if is_vault_tmp_path(vault_dir, path) {
        return false;
    }
    if let Ok(rel) = path.strip_prefix(vault_dir) {
        for comp in rel.components() {
            if let std::path::Component::Normal(os) = comp
                && let Some(name) = os.to_str()
                && is_ignored_vault_entry(name)
            {
                return false;
            }
        }
    }
    true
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
        assert!(is_relevant_path(root, &root.join("Notes.md")));
        assert!(is_relevant_path(root, &root.join(".scratchpad/tabs.json")));
        assert!(is_relevant_path(
            root,
            &root.join(".scratchpad/themes/a.ghostty")
        ));
    }
}
