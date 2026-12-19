use scratchpad_storage::format::{
    ParsedSnapshot, WAL_MAGIC, WAL_VERSION, decode_wal_stream, parse_snapshot,
};
use scratchpad_storage::{
    MANIFEST_SCHEMA_VERSION, SETTINGS_SCHEMA_VERSION, StorageBackend, ThemeId, WindowCorner,
    WorkspaceStorage,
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
