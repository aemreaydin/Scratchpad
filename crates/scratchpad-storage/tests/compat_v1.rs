use scratchpad_storage::format::{
    ParsedSnapshot, WAL_MAGIC, WAL_VERSION, decode_wal_stream, parse_snapshot,
};
use scratchpad_storage::{
    MANIFEST_SCHEMA_VERSION, SETTINGS_SCHEMA_VERSION, SYSTEM_FONT_SENTINEL, StorageBackend,
    ThemeId, VaultStorage, WindowCorner, WorkspaceStorage,
};
use std::path::PathBuf;

fn fixture_v1_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("v1")
}

#[test]
fn checked_in_v1_fixtures_replay_cleanly_without_data_loss() {
    let src = fixture_v1_dir();
    let wal_bytes = std::fs::read(src.join("tab-1.wal")).expect("read v1 tab-1.wal");
    assert_eq!(&wal_bytes[0..4], &WAL_MAGIC);
    assert_eq!(
        u16::from_le_bytes([wal_bytes[4], wal_bytes[5]]),
        WAL_VERSION
    );

    let wal_scan = decode_wal_stream(&wal_bytes);
    assert!(!wal_scan.had_corruption);
    assert_eq!(wal_scan.frames.len(), 1);
    assert_eq!(wal_scan.frames[0].seq, 2);

    let tab1_bytes = std::fs::read(src.join("tab-1.md")).expect("read v1 tab-1.md");
    assert!(matches!(
        parse_snapshot(&tab1_bytes),
        ParsedSnapshot::Valid { seq: 1, .. }
    ));

    let tmp = tempfile::tempdir().unwrap();
    for name in [
        "manifest.md",
        "meta.md",
        "tab-1.md",
        "tab-1.wal",
        "tab-2.md",
    ] {
        std::fs::copy(src.join(name), tmp.path().join(name)).expect("copy v1 fixture");
    }

    let mut ws = WorkspaceStorage::open(tmp.path()).expect("open v1 fixture workspace");
    assert_eq!(ws.manifest().version, MANIFEST_SCHEMA_VERSION);
    assert_eq!(ws.active_tab_id(), "tab-1");

    let tabs = ws.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].0.id, "tab-1");
    assert_eq!(tabs[0].0.title.as_deref(), Some("Work Notes"));
    assert_eq!(tabs[0].1, wal_scan.frames[0].body);
    assert!(tabs[0].1.contains("uncheckpointed WAL line"));
    assert!(tabs[0].1.contains("café"));
    assert!(tabs[0].1.contains('🚀'));
    assert_eq!(tabs[1].0.id, "tab-2");
    assert_eq!(tabs[1].0.title.as_deref(), Some("Archive"));
    assert_eq!(tabs[1].1, "Second tab survived upgrade");

    let meta = ws.load_metadata();
    assert!(meta.pinned);
    assert_eq!(meta.window_width, 640.0);
    assert_eq!(meta.window_height, 480.0);
    assert_eq!(meta.settings.version, SETTINGS_SCHEMA_VERSION);
    assert_eq!(meta.settings.font_size, 16.0);
    assert_eq!(meta.settings.font_weight, 500);
    assert_eq!(meta.settings.content_max_width, 600.0);
    assert_eq!(meta.settings.theme_id, ThemeId::paper());
    assert_eq!(meta.settings.window_corner, WindowCorner::TopRight);
    assert!(meta.settings.launch_at_login);

    // Checkpoint and reopen to verify zero loss across forward write cycle.
    ws.checkpoint_all().unwrap();
    drop(ws);

    let reopened = WorkspaceStorage::open(tmp.path()).unwrap();
    let tabs2 = reopened.load_tabs();
    assert_eq!(tabs2.len(), 2);
    assert_eq!(tabs2[0].1, tabs[0].1);
    assert_eq!(tabs2[1].1, "Second tab survived upgrade");
}

#[test]
fn checked_in_v1_fixtures_migrate_losslessly_to_vault_storage() {
    let src = fixture_v1_dir();
    let wal_bytes = std::fs::read(src.join("tab-1.wal")).expect("read v1 tab-1.wal");
    let wal_scan = decode_wal_stream(&wal_bytes);

    let tmp = tempfile::tempdir().unwrap();
    for name in [
        "manifest.md",
        "meta.md",
        "tab-1.md",
        "tab-1.wal",
        "tab-2.md",
    ] {
        std::fs::copy(src.join(name), tmp.path().join(name)).expect("copy v1 fixture");
    }
    // Include a legacy custom theme to verify migration into <vault>/.scratchpad/themes/.
    std::fs::create_dir_all(tmp.path().join("themes")).unwrap();
    std::fs::write(
        tmp.path().join("themes/solar.ghostty"),
        "background = #002b36\nforeground = #839496\n",
    )
    .unwrap();

    let vault = VaultStorage::open(tmp.path()).expect("migrate v1 fixtures into VaultStorage");
    assert_eq!(vault.active_tab_id(), "tab-1");
    assert!(
        vault
            .last_migration_backup()
            .is_some_and(|p| p.join("backup.done").exists()),
        "immutable v1 backup with backup.done must exist"
    );

    let tabs = vault.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].0.id, "tab-1");
    assert_eq!(tabs[0].0.title.as_deref(), Some("Work Notes"));
    assert_eq!(tabs[0].1, wal_scan.frames[0].body);
    assert_eq!(tabs[1].0.id, "tab-2");
    assert_eq!(tabs[1].0.title.as_deref(), Some("Archive"));
    assert_eq!(tabs[1].1, "Second tab survived upgrade");

    // Verify pure Markdown files (no JSON front-matter envelope) live inside <vault_dir>.
    let work_md = std::fs::read_to_string(vault.vault_dir().join("Work Notes.md")).unwrap();
    assert_eq!(work_md, wal_scan.frames[0].body);
    assert!(!work_md.starts_with("---\n{"));
    assert_eq!(
        std::fs::read_to_string(vault.vault_dir().join("Archive.md")).unwrap(),
        "Second tab survived upgrade"
    );

    // Custom theme copied into vault.
    assert!(vault.themes_dir().join("solar.ghostty").exists());

    // Portable vs. local split preserved accurately.
    assert_eq!(vault.portable_settings().font_family, SYSTEM_FONT_SENTINEL);
    assert_eq!(vault.portable_settings().font_size, 16.0);
    assert_eq!(vault.portable_settings().font_weight, 500);
    assert_eq!(vault.portable_settings().content_max_width, 600.0);
    assert_eq!(vault.portable_settings().theme_id, ThemeId::paper());

    let meta = vault.load_metadata();
    assert!(meta.pinned);
    assert_eq!(meta.window_width, 640.0);
    assert_eq!(meta.window_height, 480.0);
    assert_eq!(meta.settings.window_corner, WindowCorner::TopRight);
    assert!(meta.settings.launch_at_login);

    // Root v1 files pruned strictly after backup.done + local-state.json commit.
    for pruned in [
        "manifest.md",
        "meta.md",
        "tab-1.md",
        "tab-1.wal",
        "tab-2.md",
    ] {
        assert!(
            !tmp.path().join(pruned).exists(),
            "v1 file should be pruned: {pruned}"
        );
    }
    drop(vault);

    // Reopen is idempotent and preserves all migrated data.
    let reopened = VaultStorage::open(tmp.path()).unwrap();
    assert_eq!(reopened.load_tabs().len(), 2);
    assert_eq!(reopened.load_tabs()[0].1, wal_scan.frames[0].body);
}
