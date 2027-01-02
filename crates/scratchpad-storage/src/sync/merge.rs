use crate::sync::ledger::is_safe_theme_filename;
use crate::vault_model::{
    MAX_NOTE_FILENAME_BYTES, PortableSettings, VAULT_MANIFEST_VERSION, VaultManifest,
    VaultTabEntry, is_safe_note_filename, sanitize_note_filename,
};
use std::collections::{BTreeMap, HashSet};

/// Formats a Unix millisecond timestamp as compact UTC `YYYYMMDD-HHMMSS`.
pub fn format_conflict_timestamp(unix_ms: u64) -> String {
    let total_secs = (unix_ms / 1000) as i64;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    // Civil date from Unix days (Howard Hinnant's algorithm, zero external date crate).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn sanitize_origin_tag(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    if cleaned.is_empty() {
        "local".to_owned()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

fn unique_conflict_filename<I, S, F>(
    stem: &str,
    fallback_stem: &str,
    origin_tag: &str,
    unix_ms: u64,
    ext: &str,
    existing_filenames: I,
    is_safe: F,
) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
    F: Fn(&str) -> bool,
{
    let existing: HashSet<String> = existing_filenames
        .into_iter()
        .map(|s| s.as_ref().to_ascii_lowercase())
        .collect();
    let tag = sanitize_origin_tag(origin_tag);
    let ts = format_conflict_timestamp(unix_ms);

    let make = |suffix: &str| -> String {
        let tail = format!(".conflict-{tag}-{ts}{suffix}.{ext}");
        let max_stem = MAX_NOTE_FILENAME_BYTES.saturating_sub(tail.len());
        let cut = truncate_utf8(stem, max_stem).trim_matches(|c: char| c == '.' || c == ' ');
        let base = if cut.is_empty() { fallback_stem } else { cut };
        format!("{base}{tail}")
    };

    let first = make("");
    if is_safe(&first) && !existing.contains(&first.to_ascii_lowercase()) {
        return first;
    }
    for n in 2u64.. {
        let cand = make(&format!("-{n}"));
        if is_safe(&cand) && !existing.contains(&cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    unreachable!("u64 collision space cannot be exhausted")
}

/// Generates a collision-free conflict filename: `<stem>.conflict-<origin>-<YYYYMMDD-HHMMSS>.md`.
pub fn conflict_note_filename<I, S>(
    original_file: &str,
    origin_tag: &str,
    unix_ms: u64,
    existing_filenames: I,
) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw_stem = if original_file.len() >= 3
        && original_file[original_file.len() - 3..].eq_ignore_ascii_case(".md")
    {
        &original_file[..original_file.len() - 3]
    } else {
        original_file
    };
    let safe_base = sanitize_note_filename(Some(raw_stem), "note", std::iter::empty::<&str>());
    let stem = safe_base.strip_suffix(".md").unwrap_or("note");
    unique_conflict_filename(
        stem,
        "note",
        origin_tag,
        unix_ms,
        "md",
        existing_filenames,
        is_safe_note_filename,
    )
}

/// Generates a collision-free conflict filename for a custom theme: `<slug>.conflict-<device>-<ts>.<ext>`.
pub fn conflict_theme_filename<I, S>(
    original_file: &str,
    device_id: &str,
    unix_ms: u64,
    existing_filenames: I,
) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let (raw_stem, raw_ext) = original_file
        .rsplit_once('.')
        .unwrap_or((original_file, "ghostty"));
    let ext_lower = match raw_ext.to_ascii_lowercase().as_str() {
        "ghostty" => "ghostty",
        "theme" => "theme",
        "json" => "json",
        "jsonc" => "jsonc",
        _ => "ghostty",
    };
    let safe_base = sanitize_note_filename(Some(raw_stem), "theme", std::iter::empty::<&str>());
    let stem = safe_base.strip_suffix(".md").unwrap_or("theme");
    unique_conflict_filename(
        stem,
        "theme",
        device_id,
        unix_ms,
        ext_lower,
        existing_filenames,
        is_safe_theme_filename,
    )
}

/// Returns true if `filename` is a Scratchpad conflict copy (`*.conflict-*.md`).
pub fn is_conflict_note_filename(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    lower.ends_with(".md") && lower.contains(".conflict-")
}

/// Deterministic set-union merge of `.scratchpad/tabs.json` keyed by immutable `VaultTabEntry.id`:
/// - Starts from `incoming` order for tabs whose `.md` file exists in `existing_disk_mds`.
/// - Preserves `pinned: true` if pinned on either side; adopts incoming `title`/`file` on external rename.
/// - Appends `local`-only tabs whose `.md` file still exists in `existing_disk_mds`.
/// - Adopts any untracked top-level `*.md` files present in `existing_disk_mds` (sorted case-insensitively).
pub fn merge_vault_manifests(
    local: &VaultManifest,
    incoming: &VaultManifest,
    existing_disk_mds: &[String],
) -> VaultManifest {
    let disk_map: BTreeMap<String, String> = existing_disk_mds
        .iter()
        .filter(|f| is_safe_note_filename(f))
        .map(|f| (f.to_ascii_lowercase(), f.clone()))
        .collect();

    let local_by_id: BTreeMap<String, &VaultTabEntry> = local
        .tabs
        .iter()
        .map(|t| (t.id.to_ascii_lowercase(), t))
        .collect();

    let mut merged = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_files = HashSet::new();

    for inc in &incoming.tabs {
        if !crate::workspace_store::is_safe_tab_id(&inc.id) {
            continue;
        }
        let file_key = inc.file.to_ascii_lowercase();
        let Some(disk_file) = disk_map.get(&file_key) else {
            continue;
        };
        let id_key = inc.id.to_ascii_lowercase();
        if seen_ids.contains(&id_key) || seen_files.contains(&file_key) {
            continue;
        }
        seen_ids.insert(id_key.clone());
        seen_files.insert(file_key);
        let local_pinned = local_by_id.get(&id_key).is_some_and(|l| l.pinned);
        merged.push(VaultTabEntry {
            id: inc.id.clone(),
            file: disk_file.clone(),
            title: inc.title.clone(),
            pinned: inc.pinned || local_pinned,
        });
    }

    for loc in &local.tabs {
        let id_key = loc.id.to_ascii_lowercase();
        if seen_ids.contains(&id_key) {
            continue;
        }
        let file_key = loc.file.to_ascii_lowercase();
        let Some(disk_file) = disk_map.get(&file_key) else {
            continue;
        };
        if !seen_files.insert(file_key) {
            continue;
        }
        seen_ids.insert(id_key);
        merged.push(VaultTabEntry {
            id: loc.id.clone(),
            file: disk_file.clone(),
            title: loc.title.clone(),
            pinned: loc.pinned,
        });
    }

    let mut out = VaultManifest {
        version: VAULT_MANIFEST_VERSION,
        next_tab_seq: local.next_tab_seq.max(incoming.next_tab_seq),
        tabs: merged,
    };

    // Adopt untracked top-level *.md files (including Dropbox conflicted copies or external notes).
    for (file_key, disk_file) in &disk_map {
        if seen_files.contains(file_key) {
            continue;
        }
        let id = out.allocate_id();
        let stem = if disk_file.len() >= 3
            && disk_file[disk_file.len() - 3..].eq_ignore_ascii_case(".md")
        {
            &disk_file[..disk_file.len() - 3]
        } else {
            disk_file.as_str()
        };
        let title = if stem.eq_ignore_ascii_case(&id) {
            None
        } else {
            Some(stem.to_owned())
        };
        out.tabs.push(VaultTabEntry {
            id,
            file: disk_file.clone(),
            title,
            pinned: false,
        });
        seen_files.insert(file_key.clone());
    }

    out.sanitized()
}

/// Parses and sanitizes incoming `.scratchpad/settings.json`; returns `None` if corrupt.
pub fn parse_incoming_portable_settings(bytes: &[u8]) -> Option<PortableSettings> {
    serde_json::from_slice::<PortableSettings>(bytes)
        .ok()
        .map(PortableSettings::sanitized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_timestamp_and_filename_collisions_work() {
        // 2027-01-01T14:30:05Z
        let ts_ms = 1_798_813_805_000u64;
        assert_eq!(format_conflict_timestamp(ts_ms), "20270101-143005");

        let f1 = conflict_note_filename("Meeting Notes.md", "deadbeef", ts_ms, Vec::<&str>::new());
        assert_eq!(f1, "Meeting Notes.conflict-deadbeef-20270101-143005.md");
        assert!(is_conflict_note_filename(&f1));

        let f2 = conflict_note_filename("Meeting Notes.md", "deadbeef", ts_ms, [f1.as_str()]);
        assert_eq!(f2, "Meeting Notes.conflict-deadbeef-20270101-143005-2.md");

        let ext = conflict_note_filename("Notes.md", "external", ts_ms, Vec::<&str>::new());
        assert_eq!(ext, "Notes.conflict-external-20270101-143005.md");
    }

    #[test]
    fn conflict_theme_filename_preserves_extension() {
        let ts_ms = 1_798_813_805_000u64;
        let t = conflict_theme_filename("ocean.ghostty", "a1b2c3d4", ts_ms, Vec::<&str>::new());
        assert_eq!(t, "ocean.conflict-a1b2c3d4-20270101-143005.ghostty");
        assert!(is_safe_theme_filename(&t));
    }

    #[test]
    fn merge_vault_manifests_unions_concurrent_adds_preserves_pins_and_honors_deletes() {
        let local = VaultManifest {
            version: VAULT_MANIFEST_VERSION,
            next_tab_seq: 4,
            tabs: vec![
                VaultTabEntry {
                    id: "tab-1".into(),
                    file: "Old Name.md".into(),
                    title: Some("Old Name".into()),
                    pinned: true,
                },
                VaultTabEntry {
                    id: "tab-2".into(),
                    file: "Deleted Externally.md".into(),
                    title: Some("Deleted Externally".into()),
                    pinned: false,
                },
                VaultTabEntry {
                    id: "tab-3".into(),
                    file: "Local Only.md".into(),
                    title: Some("Local Only".into()),
                    pinned: false,
                },
            ],
        };

        let incoming = VaultManifest {
            version: VAULT_MANIFEST_VERSION,
            next_tab_seq: 5,
            tabs: vec![
                VaultTabEntry {
                    id: "tab-1".into(),
                    file: "Renamed On B.md".into(),
                    title: Some("Renamed On B".into()),
                    pinned: false,
                },
                VaultTabEntry {
                    id: "tab-4".into(),
                    file: "Added On B.md".into(),
                    title: Some("Added On B".into()),
                    pinned: true,
                },
            ],
        };

        let disk_mds = vec![
            "Renamed On B.md".to_owned(),
            "Added On B.md".to_owned(),
            "Local Only.md".to_owned(),
            "Dropbox (conflicted copy).md".to_owned(),
        ];

        let merged = merge_vault_manifests(&local, &incoming, &disk_mds);
        assert_eq!(merged.tabs.len(), 4);
        assert_eq!(merged.tabs[0].id, "tab-1");
        assert_eq!(merged.tabs[0].file, "Renamed On B.md");
        assert!(merged.tabs[0].pinned, "pinned on local must be preserved");
        assert_eq!(merged.tabs[1].id, "tab-4");
        assert!(merged.tabs[1].pinned);
        assert_eq!(merged.tabs[2].id, "tab-3");
        assert_eq!(merged.tabs[2].file, "Local Only.md");
        assert_eq!(merged.tabs[3].file, "Dropbox (conflicted copy).md");
        assert!(merged.next_tab_seq >= 6);
    }

    #[test]
    fn corrupt_incoming_portable_settings_returns_none() {
        assert!(parse_incoming_portable_settings(b"{broken").is_none());
        let valid = PortableSettings::default().to_pretty_json().unwrap();
        assert_eq!(
            parse_incoming_portable_settings(valid.as_bytes()),
            Some(PortableSettings::default())
        );
    }
}
