use crate::{make_shared_hermetic, open_scratchpad_window};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, ClipboardItem, TestAppContext};
use scratchpad_app::theme_catalog::load_custom_themes_from_dir;
use scratchpad_core::{InlineMarks, SlotDocument, TabId, from_markdown};
use scratchpad_storage::{is_safe_tab_id, is_valid_theme_id};
use std::time::{Duration, Instant};

#[gpui_kit::test]
async fn adversarial_urls_rejected_through_ui_with_zero_opened_urls(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, controller) = make_shared_hermetic(dir.path());
    let (handle, view) = open_scratchpad_window(cx, shared, 740.0, 520.0, false, None).await;

    let too_long = format!("https://example.com/{}", "a".repeat(8192));
    let bad_urls = [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "HTTPS://example.com",
        "https://",
        "http://",
        "mailto:",
        "https://trusted.example/\u{202E}moc.live",
        "https://\u{200B}evil.example",
        "https://evil.com\\@trusted.com",
        "https://example.com/a\nb",
        "https://example.com/a\0b",
        "https://example.com/has space",
        too_long.as_str(),
    ];

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for bad in bad_urls {
            view.update(cx, |v, cx| {
                v.workspace.active_mut().clear_slot();
                v.workspace.active_mut().paste_plain_text("anchor");
                v.workspace.active_mut().select_all();
                cx.notify();
            });
            window.render_frame(cx);
            window.press("secondary-k", cx);
            view.update(cx, |v, cx| {
                v.popover_input_entity().update(cx, |inp, cx| {
                    inp.set_value(bad.to_owned(), window, cx);
                });
            });
            window.press("enter", cx);
            assert_eq!(
                view.read(cx).status_text(),
                Some("Use an http://, https://, or mailto: link."),
                "Link pill must reject {bad:?}"
            );

            cx.write_to_clipboard(ClipboardItem::new_string(bad.to_owned()));
            window.press("secondary-v", cx);
            assert!(
                view.read(cx).workspace.active().link_at_caret().is_none(),
                "paste-wrap must reject {bad:?}"
            );
        }
        assert!(controller.take_opened_urls().is_empty());
    })
    .unwrap();
}

#[test]
fn id_sanitizers_and_custom_theme_security_boundaries() {
    for bad_tab in [
        "", "CON", "con", "NUL", "PRN", "AUX", "COM1", "LPT9", "META", "meta", "MANIFEST",
        "../tab-1", "tab-1.", "tab-1 ", "a/b", "a\\b",
    ] {
        assert!(
            !TabId::is_safe(bad_tab),
            "TabId::is_safe must reject {bad_tab:?}"
        );
        assert!(
            !is_safe_tab_id(bad_tab),
            "is_safe_tab_id must reject {bad_tab:?}"
        );
    }
    assert!(!is_valid_theme_id("custom:CON"));
    assert!(!is_valid_theme_id("custom:../x"));
    assert!(!is_valid_theme_id("DARK"));

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("Safe Theme.ghostty"),
        "background = #1a1b26\nforeground = #c0caf5\n",
    )
    .unwrap();
    let oversized = format!(
        "background = #1a1b26\nforeground = #c0caf5\n# {}\n",
        "x".repeat(256 * 1024 + 128)
    );
    std::fs::write(dir.path().join("too_big.ghostty"), oversized).unwrap();
    std::fs::write(
        dir.path().join("CON.foo.ghostty"),
        "background = #1a1b26\nforeground = #c0caf5\n",
    )
    .unwrap();
    let loaded = load_custom_themes_from_dir(dir.path());
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id.as_str(), "custom:safe_theme");
}

#[test]
fn adversarial_parser_and_paste_stay_within_linear_time_budget() {
    let budget = Duration::from_secs(5);
    let long_url = format!("https://example.com/{}", "u".repeat(20 * 1024));
    let brackets = "[".repeat(10_000);
    let eq_flood = "==".repeat(5_000);
    let tilde_flood = "~~".repeat(5_000);
    let caret_flood = "^^".repeat(5_000);
    let fn_flood = "[^a] ".repeat(10_000);
    let paren_bomb = ")".repeat(200_000);
    let url_flood = "https://a.com ".repeat(10_000);

    for (name, payload) in [
        ("brackets_10k", brackets.as_str()),
        ("eq_flood", eq_flood.as_str()),
        ("tilde_flood", tilde_flood.as_str()),
        ("caret_flood", caret_flood.as_str()),
        ("footnote_flood", fn_flood.as_str()),
        ("url_20k", long_url.as_str()),
        ("paren_bomb_200k", paren_bomb.as_str()),
        ("url_flood_10k", url_flood.as_str()),
    ] {
        let t0 = Instant::now();
        let blocks = from_markdown(payload);
        assert!(!blocks.is_empty());
        let mut doc = SlotDocument::new();
        let out = doc.paste_plain_text(payload);
        assert!(out.mutated || out.limit_exceeded);
        doc.assert_invariants();
        let elapsed = t0.elapsed();
        assert!(
            elapsed < budget,
            "adversarial input {name} exceeded budget: {elapsed:?}"
        );
    }

    let oversized_body = "a".repeat(scratchpad_storage::MAX_DOC_BYTES + 1);
    let oversized_snap = scratchpad_storage::encode_snapshot(1, 0, &oversized_body);
    assert!(
        matches!(
            scratchpad_storage::parse_snapshot(&oversized_snap),
            scratchpad_storage::ParsedSnapshot::Corrupt { .. }
        ),
        "parse_snapshot must reject valid-framed snapshots exceeding MAX_DOC_BYTES"
    );

    let blocks = from_markdown("**** **bold** ~~~~ ~~strike~~");
    assert!(
        blocks[0]
            .spans
            .iter()
            .any(|s| s.marks.contains(InlineMarks::BOLD))
    );
    assert!(
        blocks[0]
            .spans
            .iter()
            .any(|s| s.marks.contains(InlineMarks::STRIKETHROUGH))
    );
}

#[test]
fn storage_rejects_reparse_point_dir_and_primary() {
    use scratchpad_storage::fs_ops::{FsOps, LockGuard, WalHandle};
    use scratchpad_storage::{StorageError, WorkspaceStorage};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct ReparseFs {
        flag_dir: bool,
        flag_path_suffix: Option<&'static str>,
    }
    struct DummyLock;
    impl LockGuard for DummyLock {}

    impl FsOps for ReparseFs {
        fn ensure_dir(&self, _dir: &Path) -> io::Result<()> {
            Ok(())
        }
        fn is_reparse_point(&self, path: &Path) -> io::Result<bool> {
            if self.flag_dir {
                return Ok(true);
            }
            Ok(self
                .flag_path_suffix
                .is_some_and(|s| path.to_string_lossy().ends_with(s)))
        }
        fn exists(&self, _path: &Path) -> bool {
            false
        }
        fn read_all(&self, _path: &Path) -> io::Result<Vec<u8>> {
            Err(io::Error::from(io::ErrorKind::NotFound))
        }
        fn list_dir(&self, _dir: &Path) -> io::Result<Vec<PathBuf>> {
            Ok(Vec::new())
        }
        fn remove_file(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }
        fn acquire_exclusive_lock(
            &self,
            _path: &Path,
            _payload: &[u8],
        ) -> io::Result<Box<dyn LockGuard>> {
            Ok(Box::new(DummyLock))
        }
        fn open_wal(&self, _path: &Path) -> io::Result<Box<dyn WalHandle>> {
            Err(io::Error::other("must not open WAL on reparse point"))
        }
        fn write_and_atomic_replace(
            &self,
            _tmp: &Path,
            _target: &Path,
            _data: &[u8],
        ) -> io::Result<()> {
            Ok(())
        }
        fn snapshot_backup(&self, _src: &Path, _tmp: &Path, _dst: &Path) -> io::Result<()> {
            Ok(())
        }
        fn move_replace(&self, _src: &Path, _dst: &Path) -> io::Result<()> {
            Ok(())
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let err_dir = WorkspaceStorage::open_with_fs(
        Arc::new(ReparseFs {
            flag_dir: true,
            flag_path_suffix: None,
        }),
        dir.path().to_path_buf(),
    )
    .err()
    .expect("reparse dir must fail");
    assert!(matches!(err_dir, StorageError::ReparsePointRejected { .. }));

    let err_meta = WorkspaceStorage::open_with_fs(
        Arc::new(ReparseFs {
            flag_dir: false,
            flag_path_suffix: Some("meta.md"),
        }),
        dir.path().to_path_buf(),
    )
    .err()
    .expect("reparse meta.md must fail");
    assert!(matches!(
        err_meta,
        StorageError::ReparsePointRejected { .. }
    ));
}
