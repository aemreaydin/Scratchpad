use crate::error::{StorageError, StorageResult};
use crate::fs_ops::FsOps;
use crate::store::{StoreConfig, now_unix_ms, retry_io};
use crate::vault_model::{
    MAX_NOTE_FILENAME_BYTES, VAULT_META_DIR, VAULT_THEMES_DIR, is_safe_note_filename,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SYNC_LEDGER_VERSION: u32 = 1;
const SYNC_SUBDIR: &str = "sync";
const LEDGER_FILE: &str = "ledger.json";
const TABS_REL_PATH: &str = ".scratchpad/tabs.json";
const SETTINGS_REL_PATH: &str = ".scratchpad/settings.json";
const THEMES_REL_PREFIX: &str = ".scratchpad/themes/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VaultFileKind {
    Note,
    TabsManifest,
    PortableSettings,
    CustomTheme,
}

/// Canonical forward-slash relative path inside `<vault_dir>` belonging to the portable synced file set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VaultRelPath(String);

impl VaultRelPath {
    pub fn tabs_manifest() -> Self {
        Self(TABS_REL_PATH.to_owned())
    }

    pub fn portable_settings() -> Self {
        Self(SETTINGS_REL_PATH.to_owned())
    }

    pub fn note(filename: &str) -> Option<Self> {
        is_safe_note_filename(filename).then(|| Self(filename.to_owned()))
    }

    pub fn custom_theme(filename: &str) -> Option<Self> {
        is_safe_theme_filename(filename).then(|| Self(format!("{THEMES_REL_PREFIX}{filename}")))
    }

    /// Validates and canonicalizes a relative vault path. Returns `None` for ignored/unsafe paths.
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.is_empty() || raw.contains('\\') || raw.starts_with('/') || raw.contains("..") {
            return None;
        }
        if raw == TABS_REL_PATH {
            return Some(Self::tabs_manifest());
        }
        if raw == SETTINGS_REL_PATH {
            return Some(Self::portable_settings());
        }
        if let Some(theme_file) = raw.strip_prefix(THEMES_REL_PREFIX) {
            return Self::custom_theme(theme_file);
        }
        if !raw.contains('/') && is_safe_note_filename(raw) {
            return Some(Self(raw.to_owned()));
        }
        None
    }

    pub fn from_fs_path(vault_dir: &Path, full_path: &Path) -> Option<Self> {
        let rel = full_path.strip_prefix(vault_dir).ok()?;
        let mut parts = Vec::new();
        for comp in rel.components() {
            match comp {
                std::path::Component::Normal(os) => parts.push(os.to_str()?),
                _ => return None,
            }
        }
        Self::parse(&parts.join("/"))
    }

    pub fn to_fs_path(&self, vault_dir: &Path) -> PathBuf {
        let mut out = vault_dir.to_path_buf();
        for seg in self.0.split('/') {
            out.push(seg);
        }
        out
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn filename(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    pub fn kind(&self) -> VaultFileKind {
        if self.0 == TABS_REL_PATH {
            VaultFileKind::TabsManifest
        } else if self.0 == SETTINGS_REL_PATH {
            VaultFileKind::PortableSettings
        } else if self.0.starts_with(THEMES_REL_PREFIX) {
            VaultFileKind::CustomTheme
        } else {
            VaultFileKind::Note
        }
    }
}

/// Returns true for OS/sync-tool temp and metadata entries that must always be ignored.
pub fn is_ignored_vault_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".git"
        || lower == ".tmp"
        || lower == ".gitignore"
        || lower == ".ds_store"
        || lower == "thumbs.db"
        || lower == "desktop.ini"
        || lower.starts_with(".dropbox")
        || lower.starts_with("~$")
        || lower.ends_with(".tmp")
        || lower.ends_with(".part")
        || lower.ends_with(".crdownload")
}

pub fn is_safe_theme_filename(name: &str) -> bool {
    if name.is_empty()
        || name.len() > MAX_NOTE_FILENAME_BYTES
        || is_ignored_vault_entry(name)
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.starts_with('.')
        || name.starts_with(' ')
        || name.ends_with('.')
        || name.ends_with(' ')
    {
        return false;
    }
    if name.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2060}'..='\u{2069}'
                    | '\u{FEFF}'
                    | '<'
                    | '>'
                    | ':'
                    | '"'
                    | '|'
                    | '?'
                    | '*'
            )
    }) {
        return false;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || stem.ends_with('.') || stem.ends_with(' ') {
        return false;
    }
    let first = stem.split('.').next().unwrap_or("").trim_end();
    if matches!(
        first.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return false;
    }
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "ghostty" | "theme" | "json" | "jsonc"
    )
}

/// Returns true if a vault-relative filesystem path points inside `<vault_dir>/.scratchpad/.tmp/`.
pub fn is_vault_tmp_path(vault_dir: &Path, path: &Path) -> bool {
    let tmp_dir = vault_dir.join(VAULT_META_DIR).join(".tmp");
    path == tmp_dir || path.starts_with(&tmp_dir)
}

/// Returns true if a path is inside `<vault_dir>/.scratchpad/themes/`.
pub fn is_vault_themes_dir(vault_dir: &Path, path: &Path) -> bool {
    let themes_dir = vault_dir.join(VAULT_META_DIR).join(VAULT_THEMES_DIR);
    path == themes_dir || path.starts_with(&themes_dir)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub sha256: String,
    pub size_bytes: u64,
    pub mtime_unix_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_rev: Option<u64>,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncLedger {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_cursor: Option<String>,
    pub entries: BTreeMap<VaultRelPath, LedgerEntry>,
}

impl Default for SyncLedger {
    fn default() -> Self {
        Self {
            version: SYNC_LEDGER_VERSION,
            remote_cursor: None,
            entries: BTreeMap::new(),
        }
    }
}

impl SyncLedger {
    pub fn ledger_path(app_data_dir: &Path) -> PathBuf {
        app_data_dir.join(SYNC_SUBDIR).join(LEDGER_FILE)
    }

    pub fn load(fs: &dyn FsOps, app_data_dir: &Path, cfg: &StoreConfig) -> StorageResult<Self> {
        let path = Self::ledger_path(app_data_dir);
        if !fs.exists(&path) {
            return Ok(Self::default());
        }
        if fs
            .is_reparse_point(&path)
            .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(path.clone())))?
        {
            return Err(StorageError::ReparsePointRejected { path });
        }
        let bytes = retry_io("read_sync_ledger", cfg, false, || fs.read_all(&path))?;
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(parsed) => Ok(parsed.sanitized()),
            Err(_) => {
                // Quarantine corrupt ledger into local backups and rebuild cleanly on next reconcile.
                let backups_dir = app_data_dir.join("backups");
                let _ = fs.ensure_dir(&backups_dir);
                let ts = now_unix_ms();
                let dst = backups_dir.join(format!("ledger.json.corrupt.{ts}"));
                let tmp = backups_dir.join(format!(
                    "ledger.json.corrupt.{ts}.{}.tmp",
                    std::process::id()
                ));
                let _ = fs.write_and_atomic_replace(&tmp, &dst, &bytes);
                Ok(Self::default())
            }
        }
    }

    pub fn save(
        &self,
        fs: &dyn FsOps,
        app_data_dir: &Path,
        cfg: &StoreConfig,
    ) -> StorageResult<()> {
        let sync_dir = app_data_dir.join(SYNC_SUBDIR);
        fs.ensure_dir(&sync_dir)
            .map_err(|e| StorageError::classify_io("ensure_sync_dir", e, Some(sync_dir.clone())))?;
        let target = Self::ledger_path(app_data_dir);
        if fs
            .is_reparse_point(&target)
            .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(target.clone())))?
        {
            return Err(StorageError::ReparsePointRejected { path: target });
        }
        let mut json =
            serde_json::to_string_pretty(self).map_err(|e| StorageError::InvalidData {
                detail: format!("sync ledger serialize failed: {e}"),
            })?;
        json.push('\n');
        let mut attempt = 0u64;
        retry_io("write_sync_ledger", cfg, false, || {
            attempt += 1;
            let tmp = sync_dir.join(format!(
                "ledger.{}.{}.{attempt}.tmp",
                std::process::id(),
                now_unix_ms()
            ));
            fs.write_and_atomic_replace(&tmp, &target, json.as_bytes())
        })
    }

    pub fn sanitized(mut self) -> Self {
        self.version = SYNC_LEDGER_VERSION;
        self.entries.retain(|k, v| {
            VaultRelPath::parse(k.as_str()).is_some() && (v.deleted || is_hex_sha256(&v.sha256))
        });
        self
    }

    pub fn base_hash(&self, path: &VaultRelPath) -> Option<&str> {
        self.entries
            .get(path)
            .filter(|e| !e.deleted)
            .map(|e| e.sha256.as_str())
    }

    pub fn entry_os(&self, path: &VaultRelPath) -> Option<&LedgerEntry> {
        if let Some(e) = self.entries.get(path) {
            return Some(e);
        }
        if cfg!(any(windows, target_os = "macos")) {
            return self
                .entries
                .iter()
                .find(|(k, _)| k.as_str().eq_ignore_ascii_case(path.as_str()))
                .map(|(_, v)| v);
        }
        None
    }

    pub fn base_hash_os(&self, path: &VaultRelPath) -> Option<&str> {
        self.entry_os(path)
            .filter(|e| !e.deleted)
            .map(|e| e.sha256.as_str())
    }

    /// On case-insensitive OSes, migrates an existing case-variant ledger key to `canonical`
    /// so case-only renames preserve `base_hash` without leaking stale duplicate entries.
    pub fn rekey_case_variant(&mut self, canonical: &VaultRelPath) -> bool {
        if !cfg!(any(windows, target_os = "macos")) || self.entries.contains_key(canonical) {
            return false;
        }
        let old_key = self
            .entries
            .keys()
            .find(|k| k.as_str().eq_ignore_ascii_case(canonical.as_str()))
            .cloned();
        if let Some(old) = old_key
            && let Some(entry) = self.entries.remove(&old)
        {
            self.entries.insert(canonical.clone(), entry);
            return true;
        }
        false
    }

    pub fn base_remote_rev(&self, path: &VaultRelPath) -> Option<u64> {
        self.entries.get(path).and_then(|e| e.remote_rev)
    }

    pub fn record_synced(
        &mut self,
        path: VaultRelPath,
        sha256: String,
        size_bytes: u64,
        mtime_unix_ms: i64,
        remote_rev: Option<u64>,
    ) {
        self.entries.insert(
            path,
            LedgerEntry {
                sha256,
                size_bytes,
                mtime_unix_ms,
                remote_rev,
                deleted: false,
            },
        );
    }

    pub fn record_deleted(&mut self, path: VaultRelPath, remote_rev: Option<u64>) {
        self.entries.insert(
            path,
            LedgerEntry {
                sha256: String::new(),
                size_bytes: 0,
                mtime_unix_ms: 0,
                remote_rev,
                deleted: true,
            },
        );
    }
}

fn is_hex_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeDisposition {
    NoOp,
    PushLocal,
    ApplyIncoming,
    Converged,
    Conflict,
}

/// Pure 3-way hash classifier distinguishing no-ops (including self-write echoes),
/// one-sided edits, convergent identical edits, and true offline divergences.
pub fn classify_change(
    base: Option<&str>,
    local: Option<&str>,
    incoming: Option<&str>,
) -> ChangeDisposition {
    let local_changed = local != base;
    let incoming_changed = incoming != base;
    match (local_changed, incoming_changed) {
        (false, false) => ChangeDisposition::NoOp,
        (true, false) => ChangeDisposition::PushLocal,
        (false, true) => ChangeDisposition::ApplyIncoming,
        (true, true) if local == incoming => ChangeDisposition::Converged,
        (true, true) => ChangeDisposition::Conflict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::default_fs_ops;
    use tempfile::TempDir;

    #[test]
    fn vault_rel_path_validates_portable_set_and_rejects_junk() {
        assert_eq!(
            VaultRelPath::parse("Meeting Notes.md").map(|p| p.kind()),
            Some(VaultFileKind::Note)
        );
        assert_eq!(
            VaultRelPath::parse(".scratchpad/tabs.json").map(|p| p.kind()),
            Some(VaultFileKind::TabsManifest)
        );
        assert_eq!(
            VaultRelPath::parse(".scratchpad/settings.json").map(|p| p.kind()),
            Some(VaultFileKind::PortableSettings)
        );
        assert_eq!(
            VaultRelPath::parse(".scratchpad/themes/ocean.ghostty").map(|p| p.kind()),
            Some(VaultFileKind::CustomTheme)
        );

        for rejected in [
            "",
            ".scratchpad/.tmp/note.tmp",
            ".scratchpad/.gitignore",
            ".git/HEAD",
            ".DS_Store",
            "Thumbs.db",
            ".dropbox",
            "nested/note.md",
            "../escape.md",
            "CON.md",
            ".scratchpad/themes/CON.ghostty",
            ".scratchpad/themes/notes.txt",
            "note.md.tmp",
        ] {
            assert!(
                VaultRelPath::parse(rejected).is_none(),
                "should reject: {rejected}"
            );
        }
    }

    #[test]
    fn classify_change_truth_table_covers_all_dispositions() {
        let a = Some("aaa");
        let b = Some("bbb");
        let c = Some("ccc");

        // Self-write echo or unchanged
        assert_eq!(classify_change(a, a, a), ChangeDisposition::NoOp);
        assert_eq!(classify_change(None, None, None), ChangeDisposition::NoOp);

        // Local-only edit, create, delete
        assert_eq!(classify_change(a, b, a), ChangeDisposition::PushLocal);
        assert_eq!(classify_change(None, a, None), ChangeDisposition::PushLocal);
        assert_eq!(classify_change(a, None, a), ChangeDisposition::PushLocal);

        // Remote-only edit, create, delete
        assert_eq!(classify_change(a, a, b), ChangeDisposition::ApplyIncoming);
        assert_eq!(
            classify_change(None, None, a),
            ChangeDisposition::ApplyIncoming
        );
        assert_eq!(
            classify_change(a, a, None),
            ChangeDisposition::ApplyIncoming
        );

        // Convergent identical edit or delete on both sides
        assert_eq!(classify_change(a, b, b), ChangeDisposition::Converged);
        assert_eq!(classify_change(None, a, a), ChangeDisposition::Converged);
        assert_eq!(classify_change(a, None, None), ChangeDisposition::Converged);

        // True conflicts: edit-vs-edit, create-vs-create, edit-vs-delete, delete-vs-edit
        assert_eq!(classify_change(a, b, c), ChangeDisposition::Conflict);
        assert_eq!(classify_change(None, a, b), ChangeDisposition::Conflict);
        assert_eq!(classify_change(a, b, None), ChangeDisposition::Conflict);
        assert_eq!(classify_change(a, None, b), ChangeDisposition::Conflict);
    }

    #[test]
    fn ledger_persists_atomically_and_quarantines_corrupt_json() {
        let tmp = TempDir::new().unwrap();
        let fs = default_fs_ops();
        let cfg = StoreConfig::default();

        let mut ledger = SyncLedger {
            remote_cursor: Some("cursor-42".to_owned()),
            ..SyncLedger::default()
        };
        ledger.record_synced(
            VaultRelPath::parse("Notes.md").unwrap(),
            "a".repeat(64),
            128,
            1_700_000_000_000,
            Some(7),
        );
        ledger.save(&*fs, tmp.path(), &cfg).unwrap();

        let loaded = SyncLedger::load(&*fs, tmp.path(), &cfg).unwrap();
        assert_eq!(loaded, ledger);

        // Corrupt ledger quarantines cleanly and falls back to empty default.
        std::fs::write(SyncLedger::ledger_path(tmp.path()), "{bad json").unwrap();
        let recovered = SyncLedger::load(&*fs, tmp.path(), &cfg).unwrap();
        assert!(recovered.entries.is_empty());
        assert!(
            std::fs::read_dir(tmp.path().join("backups"))
                .unwrap()
                .flatten()
                .any(|e| e
                    .file_name()
                    .to_string_lossy()
                    .starts_with("ledger.json.corrupt."))
        );
    }
}
