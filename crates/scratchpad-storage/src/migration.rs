use crate::error::{StorageError, StorageResult};
use crate::format::{
    MAX_DOC_BYTES, ParsedSnapshot, canonicalize_lf, decode_wal_stream, parse_snapshot,
};
use crate::fs_ops::FsOps;
use crate::store::{StoreConfig, now_unix_ms, retry_io};
use crate::vault::{ensure_vault_layout, resolve_vault_dir};
use crate::vault_model::{
    LocalState, PortableSettings, VAULT_MANIFEST_VERSION, VAULT_META_DIR, VAULT_THEMES_DIR,
    VAULT_TMP_DIR, VaultManifest, VaultTabEntry, generate_device_id, sanitize_note_filename,
};
use crate::workspace_store::{
    AppMetadata, LEGACY_SLOT_COUNT, TabManifest, TabRecord, is_safe_tab_id,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const V1_TO_VAULT_BACKUP_PREFIX: &str = "backup-v1-to-vault-";
const BACKUP_DONE_MARKER: &str = "backup.done";
const LOCAL_STATE_FILE: &str = "local-state.json";
const TABS_MANIFEST_FILE: &str = "tabs.json";
const PORTABLE_SETTINGS_FILE: &str = "settings.json";
const BACKUP_GENERATIONS: usize = 3;

/// Returns true if `app_data_dir` contains any v1 root storage files (`manifest.*`, `meta.*`, `tab-*.*`, `slot-*.*`).
pub(crate) fn list_v1_root_files(fs: &dyn FsOps, app_data_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs.list_dir(app_data_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in entries {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_v1_root_filename(name) {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn is_v1_root_filename(name: &str) -> bool {
    if name == "manifest.md"
        || name == "manifest.wal"
        || name.starts_with("manifest.md.bak.")
        || name == "meta.md"
        || name == "meta.wal"
        || name.starts_with("meta.md.bak.")
    {
        return true;
    }
    if (name.starts_with("tab-") || name.starts_with("slot-"))
        && (name.ends_with(".md")
            || name.ends_with(".wal")
            || name.contains(".md.bak.")
            || name.ends_with(".tmp"))
    {
        return true;
    }
    false
}

pub(crate) fn find_completed_v1_vault_backup(
    fs: &dyn FsOps,
    backups_dir: &Path,
) -> Option<PathBuf> {
    let entries = fs.list_dir(backups_dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(V1_TO_VAULT_BACKUP_PREFIX))
                && fs.exists(&p.join(BACKUP_DONE_MARKER))
        })
        .collect();
    matches.sort();
    matches.pop()
}

pub(crate) fn prune_v1_root_files_if_migrated(
    fs: &dyn FsOps,
    app_data_dir: &Path,
    backups_dir: &Path,
) -> Option<PathBuf> {
    let backup = find_completed_v1_vault_backup(fs, backups_dir)?;
    if !fs.exists(&app_data_dir.join(LOCAL_STATE_FILE)) {
        return Some(backup);
    }
    let leftover = list_v1_root_files(fs, app_data_dir);
    for p in leftover {
        let _ = fs.remove_file(&p);
    }
    Some(backup)
}

/// Crash-safe, idempotent one-time migration from v1 root storage into the two-root vault layout.
/// Never mutates v1 root files until both `backup.done` and `local-state.json` exist on disk.
pub(crate) fn migrate_v1_to_vault(
    fs: &dyn FsOps,
    app_data_dir: &Path,
    backups_dir: &Path,
    vault_dir_override: Option<&Path>,
    cfg: &StoreConfig,
) -> StorageResult<Option<PathBuf>> {
    if fs.exists(&app_data_dir.join(LOCAL_STATE_FILE)) {
        return Ok(prune_v1_root_files_if_migrated(
            fs,
            app_data_dir,
            backups_dir,
        ));
    }

    let v1_files = list_v1_root_files(fs, app_data_dir);
    if v1_files.is_empty() {
        return Ok(None);
    }

    // Step 1: Ensure an immutable backup of all v1 files + legacy custom themes with `backup.done`.
    let backup_dir = match find_completed_v1_vault_backup(fs, backups_dir) {
        Some(existing) => existing,
        None => backup_v1_files(fs, app_data_dir, backups_dir, &v1_files, cfg)?,
    };

    // Step 2: Read v1 metadata, manifest, and tab contents purely read-only (replaying v1 WALs).
    let v1_meta = read_v1_stem_body(fs, app_data_dir, "meta", cfg)
        .and_then(|raw| serde_json::from_str::<AppMetadata>(&raw).ok())
        .map(AppMetadata::sanitized)
        .unwrap_or_default();

    let (tab_records, active_hint, next_seq, tab_bodies) =
        extract_v1_tabs_and_bodies(fs, app_data_dir, &v1_meta, cfg);

    // Step 3: Materialize pure UTF-8 .md files + .scratchpad/{tabs.json,settings.json,themes/*}.
    let vault_dir = resolve_vault_dir(app_data_dir, vault_dir_override);
    ensure_vault_layout(fs, &vault_dir)?;

    let meta_dir = vault_dir.join(VAULT_META_DIR);
    let tmp_dir = meta_dir.join(VAULT_TMP_DIR);
    let existing_on_disk: HashSet<String> =
        crate::vault::discover_vault_markdown_files(fs, &vault_dir)
            .into_iter()
            .map(|f| f.to_ascii_lowercase())
            .collect();
    let mut used_filenames: HashSet<String> = HashSet::new();
    let mut vault_tabs = Vec::with_capacity(tab_records.len());
    let mut tmp_seq = 0u64;

    for (rec, body) in tab_records.into_iter().zip(tab_bodies) {
        let canonical = canonicalize_lf(&body);
        let preferred_file = sanitize_note_filename(
            rec.title.as_deref(),
            &rec.id,
            used_filenames.iter().map(String::as_str),
        );
        // Preserve idempotent crash-retry when the same bytes are already on disk,
        // while refusing to silently overwrite a pre-existing file with different content.
        let file = if existing_on_disk.contains(&preferred_file.to_ascii_lowercase()) {
            let candidate_path = vault_dir.join(&preferred_file);
            let same_content = fs
                .read_all(&candidate_path)
                .ok()
                .is_some_and(|raw| raw == canonical.as_bytes());
            if same_content {
                preferred_file
            } else {
                let mut combined = used_filenames.clone();
                combined.extend(existing_on_disk.iter().cloned());
                sanitize_note_filename(
                    rec.title.as_deref(),
                    &rec.id,
                    combined.iter().map(String::as_str),
                )
            }
        } else {
            preferred_file
        };
        used_filenames.insert(file.to_ascii_lowercase());

        let target = vault_dir.join(&file);
        if fs.is_rejected_reparse_point(&target, true).map_err(|e| {
            StorageError::classify_io("is_rejected_reparse_point", e, Some(target.clone()))
        })? {
            return Err(StorageError::ReparsePointRejected { path: target });
        }
        retry_io("migrate_write_note", cfg, false, || {
            tmp_seq += 1;
            let tmp = tmp_dir.join(format!(
                "mig-note-{}-{}-{}.tmp",
                std::process::id(),
                tmp_seq,
                now_unix_ms()
            ));
            fs.write_vault_file_atomic(&tmp, &target, canonical.as_bytes())
        })?;

        vault_tabs.push(VaultTabEntry {
            id: rec.id,
            file,
            title: rec.title,
            pinned: false,
        });
    }

    let manifest = VaultManifest {
        version: VAULT_MANIFEST_VERSION,
        next_tab_seq: next_seq,
        tabs: vault_tabs,
    }
    .sanitized();
    let manifest_json = manifest
        .to_pretty_json()
        .map_err(|e| StorageError::InvalidData {
            detail: format!("migrated manifest serialize failed: {e}"),
        })?;
    let manifest_target = meta_dir.join(TABS_MANIFEST_FILE);
    if fs
        .is_rejected_reparse_point(&manifest_target, true)
        .map_err(|e| {
            StorageError::classify_io(
                "is_rejected_reparse_point",
                e,
                Some(manifest_target.clone()),
            )
        })?
    {
        return Err(StorageError::ReparsePointRejected {
            path: manifest_target,
        });
    }
    retry_io("migrate_write_manifest", cfg, false, || {
        tmp_seq += 1;
        let tmp = tmp_dir.join(format!(
            "mig-tabs-{}-{}-{}.tmp",
            std::process::id(),
            tmp_seq,
            now_unix_ms()
        ));
        fs.write_vault_file_atomic(&tmp, &manifest_target, manifest_json.as_bytes())
    })?;

    let portable_settings = PortableSettings::from_app_settings(&v1_meta.settings);
    let settings_json =
        portable_settings
            .to_pretty_json()
            .map_err(|e| StorageError::InvalidData {
                detail: format!("migrated settings serialize failed: {e}"),
            })?;
    let settings_target = meta_dir.join(PORTABLE_SETTINGS_FILE);
    if fs
        .is_rejected_reparse_point(&settings_target, true)
        .map_err(|e| {
            StorageError::classify_io(
                "is_rejected_reparse_point",
                e,
                Some(settings_target.clone()),
            )
        })?
    {
        return Err(StorageError::ReparsePointRejected {
            path: settings_target,
        });
    }
    retry_io("migrate_write_settings", cfg, false, || {
        tmp_seq += 1;
        let tmp = tmp_dir.join(format!(
            "mig-settings-{}-{}-{}.tmp",
            std::process::id(),
            tmp_seq,
            now_unix_ms()
        ));
        fs.write_vault_file_atomic(&tmp, &settings_target, settings_json.as_bytes())
    })?;

    // Copy any legacy custom themes from <app_data_dir>/themes/ into <vault_dir>/.scratchpad/themes/.
    copy_legacy_themes(
        fs,
        app_data_dir,
        &meta_dir.join(VAULT_THEMES_DIR),
        &tmp_dir,
        cfg,
    );

    // Step 4 (Linearization point): Atomically commit local-state.json.
    let active_tab_id = manifest
        .tabs
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(&active_hint))
        .map(|t| t.id.clone())
        .unwrap_or_else(|| manifest.tabs[0].id.clone());
    let mut local_state = LocalState::from_app_metadata(
        &v1_meta,
        generate_device_id(),
        vault_dir_override.map(Path::to_path_buf),
    );
    local_state.active_tab_id = Some(active_tab_id);
    let local_json = local_state
        .to_pretty_json()
        .map_err(|e| StorageError::InvalidData {
            detail: format!("migrated local_state serialize failed: {e}"),
        })?;
    let local_target = app_data_dir.join(LOCAL_STATE_FILE);
    if fs
        .is_reparse_point(&local_target)
        .map_err(|e| StorageError::classify_io("is_reparse_point", e, Some(local_target.clone())))?
    {
        return Err(StorageError::ReparsePointRejected { path: local_target });
    }
    retry_io("migrate_write_local_state", cfg, false, || {
        tmp_seq += 1;
        let tmp = app_data_dir.join(format!(
            "local-state.mig-{}-{}-{}.tmp",
            std::process::id(),
            tmp_seq,
            now_unix_ms()
        ));
        fs.write_and_atomic_replace(&tmp, &local_target, local_json.as_bytes())
    })?;

    // Step 5: Prune v1 root files ONLY after both backup.done and local-state.json exist.
    if fs.exists(&backup_dir.join(BACKUP_DONE_MARKER)) && fs.exists(&local_target) {
        for p in list_v1_root_files(fs, app_data_dir) {
            if matches!(fs.is_reparse_point(&p), Ok(false)) {
                let _ = fs.remove_file(&p);
            }
        }
    }

    Ok(Some(backup_dir))
}

fn backup_v1_files(
    fs: &dyn FsOps,
    app_data_dir: &Path,
    backups_dir: &Path,
    v1_files: &[PathBuf],
    cfg: &StoreConfig,
) -> StorageResult<PathBuf> {
    let backup_dir = backups_dir.join(format!(
        "{V1_TO_VAULT_BACKUP_PREFIX}{}-{}",
        now_unix_ms(),
        std::process::id()
    ));
    fs.ensure_dir(&backup_dir).map_err(|e| {
        StorageError::classify_io("ensure_v1_backup_dir", e, Some(backup_dir.clone()))
    })?;

    let mut copied = 0usize;
    for src in v1_files {
        let Some(name) = src.file_name() else {
            continue;
        };
        if matches!(fs.is_reparse_point(src), Ok(true) | Err(_)) {
            continue;
        }
        let bytes = retry_io("read_v1_backup_src", cfg, false, || fs.read_all(src))?;
        let dst = backup_dir.join(name);
        let mut attempt = 0u64;
        retry_io("write_v1_backup_dst", cfg, false, || {
            attempt += 1;
            let tmp = backup_dir.join(format!(
                "{}.{}.{attempt}.tmp",
                name.to_string_lossy(),
                now_unix_ms()
            ));
            fs.write_and_atomic_replace(&tmp, &dst, &bytes)
        })?;
        copied += 1;
    }

    // Back up legacy custom themes too if present.
    let legacy_themes = app_data_dir.join("themes");
    if fs.exists(&legacy_themes)
        && !matches!(fs.is_reparse_point(&legacy_themes), Ok(true) | Err(_))
        && let Ok(entries) = fs.list_dir(&legacy_themes)
    {
        let backup_themes = backup_dir.join("themes");
        let _ = fs.ensure_dir(&backup_themes);
        for src in entries {
            if matches!(fs.is_reparse_point(&src), Ok(true) | Err(_)) {
                continue;
            }
            let Some(name) = src.file_name() else {
                continue;
            };
            if let Ok(bytes) = fs.read_all(&src) {
                let dst = backup_themes.join(name);
                let tmp =
                    backup_themes.join(format!("{}.{}.tmp", name.to_string_lossy(), now_unix_ms()));
                let _ = fs.write_and_atomic_replace(&tmp, &dst, &bytes);
                copied += 1;
            }
        }
    }

    let marker = backup_dir.join(BACKUP_DONE_MARKER);
    let payload = format!("{{\"files\":{copied},\"ts\":{}}}", now_unix_ms());
    let mut attempt = 0u64;
    retry_io("write_v1_backup_done", cfg, false, || {
        attempt += 1;
        let tmp = backup_dir.join(format!(
            "{BACKUP_DONE_MARKER}.{}.{attempt}.tmp",
            now_unix_ms()
        ));
        fs.write_and_atomic_replace(&tmp, &marker, payload.as_bytes())
    })?;

    Ok(backup_dir)
}

fn copy_legacy_themes(
    fs: &dyn FsOps,
    app_data_dir: &Path,
    vault_themes_dir: &Path,
    tmp_dir: &Path,
    cfg: &StoreConfig,
) {
    let seq = std::sync::atomic::AtomicU64::new(1);
    let _ = crate::vault::copy_custom_themes_dir(
        fs,
        &app_data_dir.join("themes"),
        vault_themes_dir,
        tmp_dir,
        cfg,
        &seq,
        false,
    );
}

/// Read-only replay of a v1 `DurableDocStore` stem (`<stem>.md` + `.bak.1..3` + `<stem>.wal`).
fn read_v1_stem_body(fs: &dyn FsOps, dir: &Path, stem: &str, cfg: &StoreConfig) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    let mut external_primary: Option<String> = None;

    let primary = dir.join(format!("{stem}.md"));
    if fs.exists(&primary)
        && !matches!(fs.is_reparse_point(&primary), Ok(true) | Err(_))
        && let Ok(bytes) = retry_io("read_v1_primary", cfg, false, || fs.read_all(&primary))
    {
        match parse_snapshot(&bytes) {
            ParsedSnapshot::Valid { seq, body, .. } => best = Some((seq, body)),
            ParsedSnapshot::ExternalMarkdown { body } => external_primary = Some(body),
            ParsedSnapshot::Corrupt { .. } => {}
        }
    }

    // Only fall back to `.bak.1..3` when primary is not an explicit external markdown edit.
    if external_primary.is_none() {
        for g in 1..=BACKUP_GENERATIONS {
            let bak = dir.join(format!("{stem}.md.bak.{g}"));
            if !fs.exists(&bak) || matches!(fs.is_reparse_point(&bak), Ok(true) | Err(_)) {
                continue;
            }
            if let Ok(bytes) = fs.read_all(&bak)
                && let ParsedSnapshot::Valid { seq, body, .. } = parse_snapshot(&bytes)
                && best.as_ref().is_none_or(|(b_seq, _)| seq > *b_seq)
            {
                best = Some((seq, body));
            }
        }
    }

    let wal_path = dir.join(format!("{stem}.wal"));
    if fs.exists(&wal_path)
        && !matches!(fs.is_reparse_point(&wal_path), Ok(true) | Err(_))
        && let Ok(bytes) = retry_io("read_v1_wal", cfg, false, || fs.read_all(&wal_path))
    {
        let scan = decode_wal_stream(&bytes);
        if let Some(last) = scan.frames.last()
            && best.as_ref().is_none_or(|(b_seq, _)| last.seq > *b_seq)
            && last.body.len() <= MAX_DOC_BYTES
        {
            best = Some((last.seq, last.body.clone()));
        }
    }

    best.map(|(_, body)| body).or(external_primary)
}

fn extract_v1_tabs_and_bodies(
    fs: &dyn FsOps,
    dir: &Path,
    v1_meta: &AppMetadata,
    cfg: &StoreConfig,
) -> (Vec<TabRecord>, String, u64, Vec<String>) {
    if let Some(raw_manifest) = read_v1_stem_body(fs, dir, "manifest", cfg)
        && let Ok(parsed) = serde_json::from_str::<TabManifest>(&raw_manifest)
        && parsed.tabs.iter().any(|t| is_safe_tab_id(&t.id))
    {
        let clean = parsed.sanitized();
        let bodies: Vec<String> = clean
            .tabs
            .iter()
            .map(|t| read_v1_stem_body(fs, dir, &t.id, cfg).unwrap_or_default())
            .collect();
        return (clean.tabs, clean.active_tab_id, clean.next_tab_seq, bodies);
    }

    // Fallback: discover any tab-* files if manifest was missing.
    let mut tab_ids = discover_v1_tab_ids(fs, dir);
    if !tab_ids.is_empty() {
        tab_ids.sort();
        let records: Vec<TabRecord> = tab_ids
            .iter()
            .map(|id| TabRecord {
                id: id.clone(),
                title: None,
            })
            .collect();
        let bodies: Vec<String> = tab_ids
            .iter()
            .map(|id| read_v1_stem_body(fs, dir, id, cfg).unwrap_or_default())
            .collect();
        let active = v1_meta
            .active_tab_id
            .clone()
            .filter(|aid| records.iter().any(|t| &t.id == aid))
            .unwrap_or_else(|| records[0].id.clone());
        let next_seq = (records.len() as u64) + 1;
        return (records, active, next_seq, bodies);
    }

    // Fallback: direct upgrade from legacy v0.x slot-1..slot-5 files.
    let mut records = Vec::new();
    let mut bodies = Vec::new();
    let legacy_active = v1_meta.active_slot.unwrap_or(0);
    let mut active_id = None;
    for slot_num in 1..=LEGACY_SLOT_COUNT {
        let stem = format!("slot-{slot_num}");
        if let Some(body) = read_v1_stem_body(fs, dir, &stem, cfg)
            && !body.is_empty()
        {
            let id = format!("tab-{slot_num}");
            if slot_num - 1 == legacy_active {
                active_id = Some(id.clone());
            }
            records.push(TabRecord { id, title: None });
            bodies.push(body);
        }
    }
    if records.is_empty() {
        records.push(TabRecord {
            id: "tab-1".to_owned(),
            title: None,
        });
        bodies.push(String::new());
    }
    let active = active_id.unwrap_or_else(|| records[0].id.clone());
    (records, active, (LEGACY_SLOT_COUNT as u64) + 1, bodies)
}

fn discover_v1_tab_ids(fs: &dyn FsOps, dir: &Path) -> Vec<String> {
    let Ok(entries) = fs.list_dir(dir) else {
        return Vec::new();
    };
    let mut ids = HashSet::new();
    for p in entries {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("tab-")
            || name.contains(".corrupt.")
            || name.contains(".external.")
            || name.ends_with(".tmp")
        {
            continue;
        }
        let stem = name
            .strip_suffix(".md")
            .or_else(|| name.strip_suffix(".wal"))
            .or_else(|| name.split_once(".md.bak.").map(|(s, _)| s));
        if let Some(id) = stem
            && is_safe_tab_id(id)
        {
            ids.insert(id.to_owned());
        }
    }
    let mut list: Vec<String> = ids.into_iter().collect();
    list.sort();
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_ops::{LockGuard, WalHandle};
    use crate::store::default_fs_ops;
    use crate::vault::VaultStorage;
    use crate::workspace_store::{StorageBackend, WorkspaceStorage};
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};

    struct FailAtStepFs {
        inner: Arc<dyn FsOps>,
        /// 1 = fail backup.done, 2 = fail note write, 3 = fail local-state.json
        fail_step: AtomicU8,
    }

    impl FsOps for FailAtStepFs {
        fn ensure_dir(&self, dir: &Path) -> io::Result<()> {
            self.inner.ensure_dir(dir)
        }
        fn ensure_vault_dir(&self, dir: &Path) -> io::Result<()> {
            self.inner.ensure_vault_dir(dir)
        }
        fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
            self.inner.is_reparse_point(path)
        }
        fn is_rejected_reparse_point(&self, path: &Path, allow_cloud: bool) -> io::Result<bool> {
            self.inner.is_rejected_reparse_point(path, allow_cloud)
        }
        fn exists(&self, path: &Path) -> bool {
            self.inner.exists(path)
        }
        fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.inner.read_all(path)
        }
        fn list_dir(&self, dir: &Path) -> io::Result<Vec<PathBuf>> {
            self.inner.list_dir(dir)
        }
        fn remove_file(&self, path: &Path) -> io::Result<()> {
            self.inner.remove_file(path)
        }
        fn acquire_exclusive_lock(
            &self,
            path: &Path,
            payload: &[u8],
        ) -> io::Result<Box<dyn LockGuard>> {
            self.inner.acquire_exclusive_lock(path, payload)
        }
        fn open_wal(&self, path: &Path) -> io::Result<Box<dyn WalHandle>> {
            self.inner.open_wal(path)
        }
        fn write_and_atomic_replace(
            &self,
            tmp: &Path,
            target: &Path,
            data: &[u8],
        ) -> io::Result<()> {
            let step = self.fail_step.load(Ordering::SeqCst);
            let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if step == 1 && name == BACKUP_DONE_MARKER {
                return Err(io::Error::other("injected crash before backup.done"));
            }
            if step == 3 && name == LOCAL_STATE_FILE {
                return Err(io::Error::other("injected crash before local-state.json"));
            }
            self.inner.write_and_atomic_replace(tmp, target, data)
        }
        fn write_vault_file_atomic(
            &self,
            tmp: &Path,
            target: &Path,
            data: &[u8],
        ) -> io::Result<()> {
            let step = self.fail_step.load(Ordering::SeqCst);
            let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if step == 2 && name.ends_with(".md") {
                return Err(io::Error::other("injected crash mid-note write"));
            }
            self.inner.write_vault_file_atomic(tmp, target, data)
        }
        fn snapshot_backup(&self, src: &Path, tmp_link: &Path, dst: &Path) -> io::Result<()> {
            self.inner.snapshot_backup(src, tmp_link, dst)
        }
        fn move_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
            self.inner.move_replace(src, dst)
        }
    }

    #[test]
    fn migration_recovers_cleanly_from_failure_at_every_stage() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        {
            let mut ws = WorkspaceStorage::open(dir).unwrap();
            ws.commit_tab("tab-1", "alpha note").unwrap();
            ws.rename_tab("tab-1", Some("Alpha".to_owned())).unwrap();
            let t2 = ws
                .create_tab(Some("Beta".to_owned()), "beta note", false)
                .unwrap();
            ws.commit_tab(&t2.id, "beta note").unwrap();
            ws.checkpoint_all().unwrap();
        }

        // 1. Fail before backup.done: v1 files remain intact.
        let fs1 = Arc::new(FailAtStepFs {
            inner: default_fs_ops(),
            fail_step: AtomicU8::new(1),
        });
        assert!(VaultStorage::open_with_fs(fs1, dir.to_path_buf()).is_err());
        assert!(dir.join("manifest.md").exists());
        assert!(dir.join("tab-1.md").exists());

        // 2. Fail mid-note materialization: backup.done exists, v1 root files remain intact.
        let fs2 = Arc::new(FailAtStepFs {
            inner: default_fs_ops(),
            fail_step: AtomicU8::new(2),
        });
        assert!(VaultStorage::open_with_fs(fs2, dir.to_path_buf()).is_err());
        assert!(dir.join("manifest.md").exists());
        assert!(dir.join("tab-1.md").exists());

        // 3. Fail on local-state.json linearization point: v1 root files still intact.
        let fs3 = Arc::new(FailAtStepFs {
            inner: default_fs_ops(),
            fail_step: AtomicU8::new(3),
        });
        assert!(VaultStorage::open_with_fs(fs3, dir.to_path_buf()).is_err());
        assert!(dir.join("manifest.md").exists());
        assert!(!dir.join(LOCAL_STATE_FILE).exists());

        // 4. Retry cleanly: finishes migration without duplicating tabs and prunes v1 root files.
        let vault = VaultStorage::open(dir).unwrap();
        let tabs = vault.load_tabs();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].1, "alpha note");
        assert_eq!(tabs[1].1, "beta note");
        assert!(!dir.join("manifest.md").exists());
        assert!(!dir.join("tab-1.md").exists());
        drop(vault);

        // 5. Simulate leftover root v1 file after local-state.json commit (crash before prune).
        std::fs::write(dir.join("tab-99.md"), "leftover").unwrap();
        let reopened = VaultStorage::open(dir).unwrap();
        assert_eq!(reopened.load_tabs().len(), 2);
        assert!(!dir.join("tab-99.md").exists());
    }
}
