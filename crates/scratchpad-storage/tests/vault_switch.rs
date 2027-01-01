use scratchpad_storage::{
    SavedWindowPos, StorageBackend, ThemeId, VaultStorage, VaultSwitchMode, WindowCorner,
};
use tempfile::TempDir;

#[test]
fn corrupt_tabs_manifest_quarantines_and_rebuilds_from_discovered_markdown() {
    let tmp = TempDir::new().unwrap();
    {
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        vault.commit_tab("tab-1", "first note").unwrap();
        vault.rename_tab("tab-1", Some("Alpha".to_owned())).unwrap();
        vault
            .create_tab(Some("Beta".to_owned()), "second note", false)
            .unwrap();
    }

    // Corrupt tabs.json and clear local tabs.json backups to force full .md discovery rebuild.
    let backups_dir = tmp.path().join("backups");
    for entry in std::fs::read_dir(&backups_dir).unwrap().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("tabs.json.bak.")
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    std::fs::write(
        tmp.path().join("vault/.scratchpad/tabs.json"),
        "{broken json",
    )
    .unwrap();

    let reopened = VaultStorage::open(tmp.path()).unwrap();
    let tabs = reopened.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].0.title.as_deref(), Some("Alpha"));
    assert_eq!(tabs[0].1, "first note");
    assert_eq!(tabs[1].0.title.as_deref(), Some("Beta"));
    assert_eq!(tabs[1].1, "second note");

    let quarantined = std::fs::read_dir(&backups_dir).unwrap().flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with("tabs.json.corrupt.")
    });
    assert!(
        quarantined,
        "corrupt tabs.json must be quarantined in local backups"
    );
}

#[test]
fn externally_created_markdown_file_is_adopted_cleanly_on_open() {
    let tmp = TempDir::new().unwrap();
    {
        let mut vault = VaultStorage::open(tmp.path()).unwrap();
        vault.commit_tab("tab-1", "existing note").unwrap();
    }

    // Drop a brand-new external .md file into the vault (simulating VS Code or Git pull).
    std::fs::write(
        tmp.path().join("vault/External Idea.md"),
        "# External\r\nCreated outside Scratchpad",
    )
    .unwrap();

    let reopened = VaultStorage::open(tmp.path()).unwrap();
    let tabs = reopened.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].1, "existing note");
    assert_eq!(tabs[1].0.title.as_deref(), Some("External Idea"));
    assert_eq!(tabs[1].1, "# External\nCreated outside Scratchpad");
}

#[test]
fn move_existing_moves_vault_and_refuses_to_overwrite_non_empty_target() {
    let app_dir = TempDir::new().unwrap();
    let cloud_empty = TempDir::new().unwrap();
    let cloud_occupied = TempDir::new().unwrap();

    std::fs::write(
        cloud_occupied.path().join("Preexisting.md"),
        "do not overwrite",
    )
    .unwrap();

    let mut vault = VaultStorage::open(app_dir.path()).unwrap();
    vault.commit_tab("tab-1", "my important notes").unwrap();
    vault
        .rename_tab("tab-1", Some("Important".to_owned()))
        .unwrap();
    let mut meta = vault.load_metadata();
    meta.settings.theme_id = ThemeId::paper();
    meta.settings.font_size = 18.0;
    vault.save_metadata(&meta).unwrap();

    // Add a custom theme to verify themes move along with the vault.
    std::fs::write(
        vault.themes_dir().join("custom.ghostty"),
        "background = #111111\nforeground = #eeeeee\n",
    )
    .unwrap();

    // Refuses to silently overwrite a non-empty folder.
    let err = vault.switch_vault(
        Some(cloud_occupied.path().to_path_buf()),
        VaultSwitchMode::MoveExisting,
    );
    assert!(err.is_err());
    assert_eq!(
        std::fs::read_to_string(cloud_occupied.path().join("Preexisting.md")).unwrap(),
        "do not overwrite"
    );

    // Moves cleanly into an empty target folder.
    vault
        .switch_vault(
            Some(cloud_empty.path().to_path_buf()),
            VaultSwitchMode::MoveExisting,
        )
        .unwrap();
    assert!(vault.is_custom_vault());
    assert_eq!(vault.vault_dir(), cloud_empty.path());
    assert_eq!(
        std::fs::read_to_string(cloud_empty.path().join("Important.md")).unwrap(),
        "my important notes"
    );
    assert!(
        cloud_empty
            .path()
            .join(".scratchpad/themes/custom.ghostty")
            .exists()
    );
    drop(vault);

    // Reopening honors the saved custom vault path in local-state.json.
    let reopened = VaultStorage::open(app_dir.path()).unwrap();
    assert_eq!(reopened.vault_dir(), cloud_empty.path());
    assert_eq!(reopened.load_tabs()[0].1, "my important notes");
    assert_eq!(reopened.portable_settings().theme_id, ThemeId::paper());
}

#[test]
fn open_existing_attaches_second_machine_without_overwriting_notes_or_local_prefs() {
    let shared_cloud = TempDir::new().unwrap();
    let machine_a_app = TempDir::new().unwrap();
    let machine_b_app = TempDir::new().unwrap();

    // Machine A creates notes + portable settings + custom theme in the shared cloud folder.
    {
        let mut a = VaultStorage::open(machine_a_app.path()).unwrap();
        a.commit_tab("tab-1", "written on machine A").unwrap();
        a.rename_tab("tab-1", Some("Roadmap".to_owned())).unwrap();
        a.create_tab(Some("Ideas".to_owned()), "sync parity", false)
            .unwrap();
        let mut meta_a = a.load_metadata();
        meta_a.settings.theme_id = ThemeId::light();
        meta_a.settings.font_size = 17.0;
        meta_a.window_width = 900.0;
        meta_a.settings.window_corner = WindowCorner::TopLeft;
        a.save_metadata(&meta_a).unwrap();
        std::fs::write(
            a.themes_dir().join("nord.ghostty"),
            "background = #2e3440\nforeground = #eceff4\n",
        )
        .unwrap();
        a.switch_vault(
            Some(shared_cloud.path().to_path_buf()),
            VaultSwitchMode::MoveExisting,
        )
        .unwrap();
    }

    // Machine B has its own local window position, corner, launch_at_login, and device_id.
    let mut b = VaultStorage::open(machine_b_app.path()).unwrap();
    let device_b = b.local_state().device_id.clone();
    let mut meta_b = b.load_metadata();
    meta_b.window_width = 610.0;
    meta_b.window_height = 430.0;
    meta_b.manual_window_pos = Some(SavedWindowPos { x: 120, y: 240 });
    meta_b.settings.window_corner = WindowCorner::BottomRight;
    meta_b.settings.launch_at_login = true;
    meta_b.pinned = true;
    b.save_metadata(&meta_b).unwrap();

    // Machine B attaches via OpenExisting.
    b.switch_vault(
        Some(shared_cloud.path().to_path_buf()),
        VaultSwitchMode::OpenExisting,
    )
    .unwrap();

    // Remote vault content, tab order, portable settings, and custom theme loaded untouched.
    let tabs_b = b.load_tabs();
    assert_eq!(tabs_b.len(), 2);
    assert_eq!(tabs_b[0].0.title.as_deref(), Some("Roadmap"));
    assert_eq!(tabs_b[0].1, "written on machine A");
    assert_eq!(tabs_b[1].0.title.as_deref(), Some("Ideas"));
    assert_eq!(tabs_b[1].1, "sync parity");
    assert!(b.themes_dir().join("nord.ghostty").exists());
    assert_eq!(b.portable_settings().theme_id, ThemeId::light());
    assert_eq!(b.portable_settings().font_size, 17.0);

    // Machine B's local-only state was NOT clobbered.
    let loaded_b = b.load_metadata();
    assert_eq!(b.local_state().device_id, device_b);
    assert_eq!(loaded_b.window_width, 610.0);
    assert_eq!(loaded_b.window_height, 430.0);
    assert_eq!(
        loaded_b.manual_window_pos,
        Some(SavedWindowPos { x: 120, y: 240 })
    );
    assert_eq!(loaded_b.settings.window_corner, WindowCorner::BottomRight);
    assert!(loaded_b.settings.launch_at_login);
    assert!(loaded_b.pinned);

    // Verify Machine A's Roadmap.md on disk was never overwritten.
    assert_eq!(
        std::fs::read_to_string(shared_cloud.path().join("Roadmap.md")).unwrap(),
        "written on machine A"
    );
}
