use crate::{
    MockUpdateController, make_shared_hermetic, open_scratchpad_window, open_settings_window,
};
use gpui_kit::test::{TestAppContextExt as _, TestInput, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, ClipboardItem, ElementInputHandler, InputEvent as _, Modifiers,
    TestAppContext, point, px,
};
use parking_lot::Mutex;
use scratchpad_app::settings_view::SettingsSection;
use scratchpad_app::update_service::{
    InstallMode, UpdateErrorKind, UpdateState, VerifiedUpdateOffer,
};
use scratchpad_app::view::PopoverMode;
use scratchpad_core::{BlockKind, InlineMarks, LineAffinity, Position};
use scratchpad_platform::update::{AssetKind, ManifestAsset, SemVer, UpdateChannel};
use scratchpad_storage::{
    AppSettings, StorageBackend, ThemeId, UpdateHandoffReceipt, WorkspaceStorage,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn sample_offer() -> VerifiedUpdateOffer {
    VerifiedUpdateOffer {
        version: SemVer {
            major: 9,
            minor: 9,
            patch: 0,
            pre: Vec::new(),
        },
        release_url: "https://github.com/aemreaydin/Scratchpad/releases/tag/v9.9.0".to_owned(),
        sequence: 42,
        published_at_unix: 1_800_000_000,
        channel: UpdateChannel::Stable,
        release_notes: "Test notes".to_owned(),
        asset: ManifestAsset {
            kind: AssetKind::NsisInstaller,
            os: "windows".to_owned(),
            arch: "x86_64".to_owned(),
            filename: "Scratchpad-9.9.0-windows-x86_64-setup.exe".to_owned(),
            url: "https://github.com/aemreaydin/Scratchpad/releases/download/v9.9.0/Scratchpad-9.9.0-windows-x86_64-setup.exe".to_owned(),
            size_bytes: 12_345_678,
            sha256_hex: "0".repeat(64),
            authenticode_required: false,
            authenticode_thumbprint: None,
            macos_team_id: None,
        },
        expected_sha256: [0u8; 32],
    }
}

fn link_modifier() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers {
            platform: true,
            ..Default::default()
        }
    } else {
        Modifiers {
            control: true,
            ..Default::default()
        }
    }
}

fn click_point(
    window: &mut gpui_kit::Window,
    pt: gpui_kit::Point<gpui_kit::Pixels>,
    mods: Modifiers,
    cx: &mut gpui_kit::App,
) {
    window.dispatch_event(
        gpui_kit::MouseDownEvent {
            button: gpui_kit::MouseButton::Left,
            position: pt,
            modifiers: mods,
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input(),
        cx,
    );
    window.dispatch_event(
        gpui_kit::MouseUpEvent {
            button: gpui_kit::MouseButton::Left,
            position: pt,
            modifiers: mods,
            click_count: 1,
        }
        .to_platform_input(),
        cx,
    );
    window.render_frame(cx);
}

#[gpui_kit::test]
async fn extended_markdown_features_and_pointer_hit_testing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, controller) = make_shared_hermetic(dir.path());
    let (handle, view) =
        open_scratchpad_window(cx, shared.clone(), 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            let md = [
                "# Spec Title",
                "* [ ] star task",
                "+ [x] plus task",
                "- [ ]",
                "==hi== H~2~O x^2^ [docs](https://example.com/docs) <https://auto.example> <user@example.org> [^n1]",
                "Term",
                ": Definition body",
                "```rust",
                "let z = 0;",
                "```",
                " ```rust",
                " let a = 1;",
                " ```",
                "   ```rust",
                "   let b = 3;",
                "   ```",
                "    ```notfence",
                "[^n1]: Footnote target",
            ]
            .join("\n");
            v.workspace.active_mut().paste_plain_text(&md);
            cx.notify();
        });
        window.render_frame(cx);

        view.read(cx).workspace.active().assert_invariants();
        let blocks = view.read(cx).workspace.active().blocks();
        assert_eq!(blocks[0].kind, BlockKind::Heading(1));
        assert!(matches!(blocks[1].kind, BlockKind::Checklist { checked: false, .. }));
        assert!(matches!(blocks[2].kind, BlockKind::Checklist { checked: true, .. }));
        assert!(matches!(blocks[3].kind, BlockKind::Checklist { checked: false, .. }));
        assert!(blocks[4].spans.iter().any(|s| s.marks.contains(InlineMarks::HIGHLIGHT)));
        assert!(blocks[4].spans.iter().any(|s| s.marks.contains(InlineMarks::SUBSCRIPT)));
        assert!(blocks[4].spans.iter().any(|s| s.marks.contains(InlineMarks::SUPERSCRIPT)));
        assert!(blocks[4].spans.iter().any(|s| s.link.as_deref() == Some("https://auto.example")));
        assert!(blocks[4].spans.iter().any(|s| s.link.as_deref() == Some("mailto:user@example.org")));
        assert!(!blocks[4].footnote_refs.is_empty());
        assert_eq!(blocks[6].kind, BlockKind::DefinitionDesc);
        assert!(matches!(&blocks[7].kind, BlockKind::CodeBlock { language: Some(l) } if l == "rust"));
        assert!(matches!(&blocks[8].kind, BlockKind::CodeBlock { language: Some(l) } if l == "rust"));
        assert!(matches!(&blocks[9].kind, BlockKind::CodeBlock { language: Some(l) } if l == "rust"));
        assert_eq!(blocks[10].kind, BlockKind::CodeBlock { language: None });
        assert_eq!(blocks[10].text, "```notfence");
        let fn_def_ix = view
            .read(cx)
            .workspace
            .active()
            .find_footnote_def("n1")
            .expect("footnote def n1");
        assert!(matches!(&blocks[fn_def_ix].kind, BlockKind::FootnoteDef { id } if id == "n1"));

        let cb_center = view
            .read(cx)
            .last_layout
            .blocks
            .iter()
            .find(|b| b.block_index == 1)
            .and_then(|b| b.checkbox_hit_rect)
            .expect("checkbox hit rect for block 1")
            .center();
        click_point(window, cb_center, Modifiers::default(), cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[1].kind,
            BlockKind::Checklist { checked: true, .. }
        ));

        let link_span = view.read(cx).workspace.active().blocks()[4]
            .spans
            .iter()
            .find(|s| s.link.as_deref() == Some("https://example.com/docs"))
            .expect("docs link span")
            .range
            .clone();
        let link_caret = view
            .read(cx)
            .last_layout
            .caret_bounds(
                Position::new(4, link_span.start + 1),
                LineAffinity::Downstream,
            )
            .expect("link caret bounds");
        let link_pt = point(link_caret.left() + px(2.0), link_caret.center().y);
        window.dispatch_event(
            gpui_kit::MouseMoveEvent {
                position: link_pt,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).effective_footer_text(),
            "https://example.com/docs"
        );

        click_point(window, link_pt, link_modifier(), cx);
        assert_eq!(
            controller.take_opened_urls(),
            vec!["https://example.com/docs".to_owned()]
        );

        let fn_range = view.read(cx).workspace.active().blocks()[4].footnote_refs[0]
            .range
            .clone();
        let fn_caret = view
            .read(cx)
            .last_layout
            .caret_bounds(Position::new(4, fn_range.start + 1), LineAffinity::Downstream)
            .expect("footnote ref caret bounds");
        let fn_pt = point(fn_caret.left() + px(2.0), fn_caret.center().y);
        click_point(window, fn_pt, link_modifier(), cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, fn_def_ix);

        window.press("secondary-[", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, 4);

        view.update(cx, |v, cx| {
            v.workspace
                .active_mut()
                .set_cursor(Position::new(4, fn_range.start), false);
            cx.notify();
        });
        window.render_frame(cx);
        window.press("secondary-enter", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, fn_def_ix);
        window.press("secondary-[", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, 4);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn keystroke_checklist_triggers_and_collapsed_apply_link_in_inline_code(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, controller) = make_shared_hermetic(dir.path());
    let (handle, view) = open_scratchpad_window(cx, shared, 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("- [] ", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Checklist { checked: false, .. }
        ));
        window.input("buy milk", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].text,
            "buy milk"
        );

        window.press("secondary-shift-delete", cx);
        assert!(view.read(cx).workspace.active().is_empty());

        window.input("* [ ] task", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Checklist { checked: false, .. }
        ));

        window.press("secondary-shift-delete", cx);
        assert!(view.read(cx).workspace.active().is_empty());
        window.input("+ [x] done", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Checklist { checked: true, .. }
        ));

        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            v.workspace
                .active_mut()
                .paste_plain_text("`inline code` plain");
            v.workspace
                .active_mut()
                .set_cursor(Position::new(0, 4), false);
            cx.notify();
        });
        window.render_frame(cx);
        window.press("secondary-k", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::Link);
        window.input("https://example.com", cx);
        window.press("enter", cx);
        assert_eq!(
            view.read(cx).status_text(),
            Some("Links can't be added inside code or horizontal rules.")
        );
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].text,
            "inline code plain"
        );
        assert!(controller.take_opened_urls().is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn all_editing_formatting_tab_and_clipboard_actions_roundtrip_hermetically(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, controller) = make_shared_hermetic(dir.path());
    let (handle, view) =
        open_scratchpad_window(cx, shared.clone(), 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("hello world", cx);
        window.press("backspace", cx);
        window.input("d", cx);
        window.press("secondary-a", cx);
        window.press("secondary-b", cx);
        window.press("secondary-i", cx);
        window.press("secondary-shift-s", cx);
        window.press("secondary-shift-c", cx);
        let md_writes = controller.take_clipboard_writes();
        assert_eq!(md_writes.len(), 1);
        assert_eq!(md_writes[0].0, "***~~hello world~~***");

        window.press("secondary-alt-c", cx);
        assert_eq!(controller.take_clipboard_writes()[0].0, "hello world");

        window.press("secondary-c", cx);
        assert_eq!(
            controller.take_clipboard_writes()[0].0,
            "***~~hello world~~***"
        );

        window.press("secondary-\\", cx);
        assert!(
            view.read(cx).workspace.active().blocks()[0]
                .spans
                .is_empty()
        );

        window.press("secondary-e", cx);
        assert!(
            view.read(cx).workspace.active().blocks()[0]
                .spans
                .iter()
                .any(|s| s.marks.contains(InlineMarks::CODE))
        );
        window.press("secondary-\\", cx);

        window.press("secondary-alt-1", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Heading(1)
        );
        window.press("secondary-alt-2", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Heading(2)
        );
        window.press("secondary-alt-3", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Heading(3)
        );
        window.press("secondary-alt-0", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Paragraph
        );
        window.press("secondary-shift-8", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::BulletList { .. }
        ));
        window.press("tab", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind.indent(),
            1
        );
        window.press("shift-tab", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind.indent(),
            0
        );
        window.press("secondary-shift-7", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::NumberedList { .. }
        ));
        window.press("secondary-l", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Checklist { .. }
        ));
        window.press("secondary-shift-.", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Blockquote { depth: 1 }
        );
        window.press("secondary-shift-e", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::CodeBlock { .. }
        ));
        window.press("secondary-z", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Blockquote { depth: 1 }
        );
        window.press("secondary-shift-z", cx);
        assert!(matches!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::CodeBlock { .. }
        ));

        window.press("secondary-alt-0", cx);
        window.press("secondary-shift-e", cx);
        window.press("secondary-alt-0", cx);
        window.press("end", cx);
        window.press("shift-enter", cx);
        window.input("second line", cx);
        window.press("alt-up", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].text,
            "second line"
        );
        window.press("alt-down", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[1].text,
            "second line"
        );
        window.press("secondary-shift-k", cx);
        assert_eq!(view.read(cx).workspace.active().blocks().len(), 1);
        window.press("secondary-z", cx);
        assert_eq!(view.read(cx).workspace.active().blocks().len(), 2);

        window.press("home", cx);
        window.press("shift-end", cx);
        window.press("secondary-x", cx);
        assert_eq!(controller.take_clipboard_writes()[0].0, "second line");
        window.press("secondary-z", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[1].text,
            "second line"
        );

        window.press("secondary-shift-p", cx);
        assert!(controller.topmost.load(Ordering::SeqCst));
        assert!(view.read(cx).pinned);
        window.press("secondary-w", cx);
        assert_eq!(controller.hidden_calls.load(Ordering::SeqCst), 1);

        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            cx.notify();
        });
        cx.write_to_clipboard(ClipboardItem::new_string(
            "**parsed** [bad](javascript:alert(1))".to_owned(),
        ));
        window.press("secondary-v", cx);
        assert!(
            view.read(cx).workspace.active().blocks()[0]
                .spans
                .iter()
                .all(|s| s.link.is_none())
        );
        assert!(
            view.read(cx).workspace.active().blocks()[0]
                .spans
                .iter()
                .any(|s| s.marks.contains(InlineMarks::BOLD))
        );
        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            cx.notify();
        });
        cx.write_to_clipboard(ClipboardItem::new_string("**raw**".to_owned()));
        window.press("secondary-shift-v", cx);
        assert_eq!(view.read(cx).workspace.active().blocks()[0].text, "**raw**");

        window.press("secondary-t", cx);
        window.input("Tab Two", cx);
        window.press("secondary-t", cx);
        window.input("Tab Three", cx);
        assert_eq!(view.read(cx).workspace.tab_count(), 3);
        let tab3_id = view.read(cx).workspace.active_tab_id().as_str().to_owned();
        window.press("f2", cx);
        window.press("secondary-a", cx);
        window.input("Notes Three", cx);
        window.press("enter", cx);
        assert_eq!(
            view.read(cx)
                .workspace
                .tab_title(view.read(cx).workspace.active_tab_index()),
            "Notes Three"
        );
        window.press("secondary-shift-pageup", cx);
        assert_eq!(view.read(cx).workspace.active_tab_index(), 1);
        window.press("secondary-shift-pagedown", cx);
        assert_eq!(view.read(cx).workspace.active_tab_index(), 2);
        window.press("ctrl-tab", cx);
        assert_eq!(view.read(cx).workspace.active_tab_index(), 0);
        window.press("ctrl-shift-tab", cx);
        assert_eq!(view.read(cx).workspace.active_tab_index(), 2);
        window.press("secondary-1", cx);
        assert_eq!(view.read(cx).workspace.active_tab_index(), 0);
        window.press("secondary-3", cx);
        assert_eq!(view.read(cx).workspace.active_tab_id().as_str(), tab3_id);

        window.press("secondary-f", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::Find);
        window.input("Three", cx);
        window.press("enter", cx);
        assert_eq!(view.read(cx).find_matches.len(), 1);
        window.press("secondary-shift-w", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::None);
        assert!(view.read(cx).editor_focus_handle().is_focused(window));
        assert_eq!(view.read(cx).workspace.tab_count(), 2);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn live_two_window_settings_sync_and_all_update_states(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, _controller) = make_shared_hermetic(dir.path());
    let (popup_handle, popup_view) =
        open_scratchpad_window(cx, shared.clone(), 740.0, 520.0, false, None).await;

    let applied = Arc::new(Mutex::new(Vec::<AppSettings>::new()));
    let applied_cb = applied.clone();
    let popup_for_cb = popup_view.clone();
    let shared_for_cb = shared.clone();
    let on_apply: scratchpad_app::settings_view::ApplySettingsFn =
        Arc::new(move |new_settings, cx| {
            let clean = new_settings.sanitized();
            applied_cb.lock().push(clean.clone());
            *shared_for_cb.settings.lock() = clean.clone();
            let _ = popup_handle.update(cx, |_, window, cx| {
                popup_for_cb.update(cx, |v, cx| v.apply_settings(clean, false, cx));
                window.refresh();
            });
        });

    let upd_ctrl = Arc::new(MockUpdateController {
        mode: InstallMode::WindowsNsis,
        ..Default::default()
    });
    let (settings_handle, settings_view, _rx) = open_settings_window(
        cx,
        AppSettings::default(),
        SettingsSection::General,
        false,
        UpdateState::Idle,
        upd_ctrl.clone(),
        on_apply,
    )
    .await;

    cx.update_window(settings_handle, |_, window, cx| {
        window.render_frame(cx);
        for sec in SettingsSection::ALL {
            settings_view.update(cx, |v, cx| v.select_section(sec, cx));
            window.render_frame(cx);
            assert_eq!(settings_view.read(cx).section, sec);
        }

        settings_view.update(cx, |v, cx| {
            v.select_section(SettingsSection::Appearance, cx)
        });
        window.render_frame(cx);
        window.click("theme-card-dracula", cx);
        assert_eq!(
            settings_view.read(cx).settings.theme_id,
            ThemeId::from_raw("dracula")
        );

        settings_view.update(cx, |v, cx| v.select_section(SettingsSection::Updates, cx));
        let all_states = vec![
            (UpdateState::Idle, "Check for updates"),
            (UpdateState::Checking, "Cancel"),
            (
                UpdateState::UpToDate {
                    checked_at_unix: 1_800_000_000,
                    manifest_seq: Some(1),
                },
                "Check again",
            ),
            (
                UpdateState::UpdateAvailable {
                    offer: Box::new(sample_offer()),
                },
                "Download & verify",
            ),
            (
                UpdateState::Downloading {
                    version: "9.9.0".to_owned(),
                    bytes_received: 500,
                    total_bytes: 1000,
                },
                "Cancel",
            ),
            (
                UpdateState::Verifying {
                    version: "9.9.0".to_owned(),
                },
                "Verifying…",
            ),
            (
                UpdateState::ReadyToInstall {
                    version: "9.9.0".to_owned(),
                    staged_path: PathBuf::from("dummy.exe"),
                    authenticode_verified: true,
                    release_url: "https://github.com/aemreaydin/Scratchpad/releases/tag/v9.9.0"
                        .to_owned(),
                },
                "Install & restart",
            ),
            (
                UpdateState::Installing {
                    version: "9.9.0".to_owned(),
                },
                "Installing…",
            ),
            (
                UpdateState::JustUpdated {
                    from_version: Some("0.6.0".to_owned()),
                    version: "0.7.0".to_owned(),
                },
                "Check for updates",
            ),
            (
                UpdateState::Error {
                    kind: UpdateErrorKind::Network,
                    message: "Offline".to_owned(),
                    retryable: true,
                    fallback_url: "https://github.com/aemreaydin/Scratchpad/releases".to_owned(),
                },
                "Retry",
            ),
        ];
        for (state, expected_btn) in all_states {
            settings_view.update(cx, |v, cx| v.set_update_state(state, cx));
            window.render_frame(cx);
            let btn = window.find("updates-primary-btn");
            assert!(btn.visible());
            assert_eq!(btn.label(), Some(expected_btn));
        }
        window.press("escape", cx);
    })
    .unwrap();

    cx.update_window(popup_handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(popup_view.read(cx).theme().id, ThemeId::from_raw("dracula"));
    })
    .unwrap();
    assert!(!applied.lock().is_empty());
}

#[gpui_kit::test]
async fn ime_cjk_emoji_zwj_footnote_and_escape_cancel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, _controller) = make_shared_hermetic(dir.path());
    let (handle, view) = open_scratchpad_window(cx, shared, 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let bounds = view.read(cx).last_layout.canvas_bounds;
        let mut ime = TestInput::new(ElementInputHandler::new(bounds, view.clone()), window);

        ime.compose_text(None, "nihao", Some(0..5), cx);
        assert!(ime.marked_text_range(cx).is_some());
        ime.commit_text("你好", cx);
        assert!(ime.marked_text_range(cx).is_none());
        assert_eq!(view.read(cx).workspace.active().blocks()[0].text, "你好");

        ime.compose_text(None, "かな", None, cx);
        assert!(ime.marked_text_range(cx).is_some());
        window.press("escape", cx);
        assert!(view.read(cx).workspace.active().marked_range().is_none());

        let bounds = view.read(cx).last_layout.canvas_bounds;
        let mut ime = TestInput::new(ElementInputHandler::new(bounds, view.clone()), window);
        ime.compose_text(None, "かん", None, cx);
        assert!(ime.marked_text_range(cx).is_some());
        ime.compose_text(None, "", None, cx);
        assert!(ime.marked_text_range(cx).is_none());

        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            v.workspace.active_mut().paste_plain_text("a😀b👨‍👩‍👧[^1]z");
            cx.notify();
        });
        window.render_frame(cx);
        let len_u16 = view
            .read(cx)
            .workspace
            .active()
            .pos_to_global_utf16(Position::new(
                0,
                view.read(cx).workspace.active().blocks()[0].text.len(),
            ));
        for u16_off in 0..=len_u16 {
            view.update(cx, |v, _| {
                v.workspace
                    .active_mut()
                    .set_selection_from_global_utf16(u16_off..u16_off, false);
                v.workspace.active().assert_invariants();
            });
        }
    })
    .unwrap();
}

#[gpui_kit::test]
async fn turkish_unicode_casefold_find_mixed_length_regression(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, _controller) = make_shared_hermetic(dir.path());
    let (handle, view) = open_scratchpad_window(cx, shared, 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.workspace.active_mut().paste_plain_text("İaẞ");
            cx.notify();
        });
        window.render_frame(cx);
        let matches = view.read(cx).workspace.active().find_matches("a");
        assert_eq!(matches.len(), 1);
        let text = &view.read(cx).workspace.active().blocks()[0].text;
        assert_eq!(&text[matches[0].range.clone()], "a");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn debounced_save_status_timer_handoff_and_cold_reopen_reliability(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, _controller) = make_shared_hermetic(dir.path());
    let (handle, view) =
        open_scratchpad_window(cx, shared.clone(), 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.set_status_for("Saved!", Duration::from_millis(200), cx)
        });
        assert_eq!(view.read(cx).status_text(), Some("Saved!"));
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(2), |_, cx| {
        view.read(cx).status_text().is_none()
    })
    .await;

    // Closing a non-active tab must not drop the active tab's edit or a stale gen on another tab.
    cx.update_window(handle, |_, window, cx| {
        window.input("Keep me", cx);
        let first_id = view.read(cx).workspace.active_tab_id().as_str().to_owned();
        window.press("secondary-t", cx);
        let second_id = view.read(cx).workspace.active_tab_id().as_str().to_owned();
        window.input("Second tab", cx);
        window.press("secondary-1", cx);
        window.input("!", cx);

        let stale_first = shared.next_tab_save_gen(&first_id);
        let _latest_second = shared.next_tab_save_gen(&second_id);
        shared
            .commit_tab_ordered(&first_id, "Keep me!", stale_first)
            .expect("per-tab gen must not be invalidated by edits to second tab");

        *shared.pending_update_handoff.lock() = Some(UpdateHandoffReceipt {
            from_version: "0.7.0".to_owned(),
            target_version: "0.8.0".to_owned(),
            staged_filename: Some("Scratchpad-0.8.0-windows-x86_64-setup.exe".to_owned()),
            popup_visible: true,
            settings_open: false,
            settings_section: None,
            active_tab_id: Some(first_id),
            cursor_offset: Some(3),
            selection_anchor: Some(3),
            scroll_y: Some(0.0),
        });
        view.update(cx, |v, _| v.flush_sync_all());
    })
    .unwrap();

    // Release file lock even if detached tasks still hold Arc<SharedAppState>.
    let dummy_dir = tempfile::tempdir().expect("dummy tempdir");
    {
        let replacement: Box<dyn StorageBackend> =
            Box::new(WorkspaceStorage::open(dummy_dir.path()).expect("open dummy storage"));
        let old = std::mem::replace(&mut *shared.storage.lock(), replacement);
        drop(old);
    }
    let _ = cx.update_window(handle, |_, window, _| window.remove_window());
    drop(view);
    drop(shared);
    let reopened = WorkspaceStorage::open(dir.path()).expect("reopen storage");
    let meta = reopened.load_metadata().sanitized();
    assert_eq!(meta.pending_update_handoff.unwrap().target_version, "0.8.0");
    let tabs = reopened.load_tabs();
    assert_eq!(tabs.len(), 2);
    assert!(tabs.iter().any(|(_, md)| md.contains("Keep me!")));
    assert!(tabs.iter().any(|(_, md)| md.contains("Second tab")));
}

#[gpui_kit::test]
async fn corrupt_primary_quarantined_and_bak_rotation_recovered(_cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let active_id = {
        let mut store = WorkspaceStorage::open(dir.path()).expect("open");
        let id = store.active_tab_id().to_owned();
        for ver in ["v1", "v2", "v3", "v4"] {
            store.commit_tab(&id, ver).expect("commit");
            store.checkpoint_all().expect("checkpoint");
        }
        id
    };
    for bak_gen in 1..=3 {
        assert!(
            dir.path()
                .join(format!("{active_id}.md.bak.{bak_gen}"))
                .exists(),
            "missing .bak.{bak_gen} after 4 checkpoints"
        );
    }
    let primary = dir.path().join(format!("{active_id}.md"));
    std::fs::write(&primary, b"\xFF\xFE\x00corrupt").expect("corrupt primary");

    let reopened = WorkspaceStorage::open(dir.path()).expect("recover storage");
    let recovered = reopened
        .load_tabs()
        .into_iter()
        .find(|(rec, _)| rec.id == active_id)
        .map(|(_, md)| md)
        .expect("tab present");
    assert_eq!(recovered, "v3");
    let has_quarantine = std::fs::read_dir(dir.path())
        .expect("read dir")
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
    assert!(has_quarantine);
}

#[gpui_kit::test]
async fn narrow_332x420_footer_precedence_via_pointer_hover(cx: &mut TestAppContext) {
    for (w, h) in [(740.0f32, 520.0f32), (332.0f32, 420.0f32)] {
        let dir = tempfile::tempdir().expect("tempdir");
        let (shared, _controller) = make_shared_hermetic(dir.path());
        let (handle, view) =
            open_scratchpad_window(cx, shared, w, h, true, Some("Hotkey conflict".to_owned()))
                .await;

        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.workspace
                    .active_mut()
                    .paste_plain_text("[a](https://caret.example) [b](https://hover.example)");
                v.workspace
                    .active_mut()
                    .set_cursor(Position::new(0, 0), false);
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                view.read(cx).effective_footer_text(),
                "https://caret.example"
            );

            let hover_span = view.read(cx).workspace.active().blocks()[0]
                .spans
                .iter()
                .find(|s| s.link.as_deref() == Some("https://hover.example"))
                .expect("hover link span")
                .range
                .clone();
            let hover_caret = view
                .read(cx)
                .last_layout
                .caret_bounds(Position::new(0, hover_span.start), LineAffinity::Downstream)
                .expect("hover caret bounds");
            let hover_pt = point(hover_caret.left() + px(1.0), hover_caret.center().y);
            window.dispatch_event(
                gpui_kit::MouseMoveEvent {
                    position: hover_pt,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            assert_eq!(
                view.read(cx).effective_footer_text(),
                "https://hover.example"
            );

            window.dispatch_event(
                gpui_kit::MouseMoveEvent {
                    position: point(px(1.0), px(1.0)),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
            view.update(cx, |v, cx| {
                v.workspace
                    .active_mut()
                    .set_cursor(Position::new(0, 1), false);
                v.workspace.active_mut().clear_slot();
                v.status_pill = Some(("Status notice".to_owned(), std::time::Instant::now()));
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(view.read(cx).effective_footer_text(), "Status notice");

            view.update(cx, |v, cx| {
                v.status_pill = None;
                cx.notify();
            });
            assert_eq!(view.read(cx).effective_footer_text(), "0w · 0c");
        })
        .unwrap();
    }
}

#[gpui_kit::test]
async fn remaining_navigation_delete_and_escape_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, controller) = make_shared_hermetic(dir.path());
    let (handle, view) = open_scratchpad_window(cx, shared, 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            v.workspace
                .active_mut()
                .paste_plain_text("alpha beta\ngamma delta");
            cx.notify();
        });
        window.render_frame(cx);

        let (
            word_right,
            word_left,
            select_word_right,
            select_word_left,
            backspace_word,
            delete_word,
        ) = if cfg!(target_os = "macos") {
            (
                "alt-right",
                "alt-left",
                "alt-shift-right",
                "alt-shift-left",
                "alt-backspace",
                "alt-delete",
            )
        } else {
            (
                "secondary-right",
                "secondary-left",
                "secondary-shift-right",
                "secondary-shift-left",
                "secondary-backspace",
                "secondary-delete",
            )
        };

        // DocStart/DocEnd, Move*/Select*, LineEnd/SelectLineStart
        window.press("secondary-home", cx);
        assert_eq!(
            view.read(cx).workspace.active().selection().head,
            Position::new(0, 0)
        );
        window.press("right", cx);
        assert_eq!(
            view.read(cx).workspace.active().selection().head,
            Position::new(0, 1)
        );
        window.press("left", cx);
        assert_eq!(
            view.read(cx).workspace.active().selection().head,
            Position::new(0, 0)
        );
        window.press(word_right, cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.offset, 5);
        window.press(word_left, cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.offset, 0);
        window.press("down", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, 1);
        window.press("up", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, 0);

        window.press("shift-right", cx);
        assert!(!view.read(cx).workspace.active().selection().is_collapsed());
        window.press("shift-left", cx);
        assert!(view.read(cx).workspace.active().selection().is_collapsed());
        window.press(select_word_right, cx);
        assert_eq!(
            view.read(cx)
                .workspace
                .active()
                .selected_plain_text()
                .as_deref(),
            Some("alpha")
        );
        window.press(select_word_left, cx);
        assert!(view.read(cx).workspace.active().selection().is_collapsed());
        window.press("shift-down", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, 1);
        window.press("shift-up", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.block, 0);
        window.press("end", cx);
        assert_eq!(view.read(cx).workspace.active().selection().head.offset, 10);
        window.press("shift-home", cx);
        assert_eq!(
            view.read(cx)
                .workspace
                .active()
                .selected_plain_text()
                .as_deref(),
            Some("alpha beta")
        );
        window.press("escape", cx);
        assert!(view.read(cx).workspace.active().selection().is_collapsed());
        window.press("escape", cx);
        assert_eq!(controller.hidden_calls.load(Ordering::SeqCst), 1);

        // Delete, BackspaceWord, DeleteWord, DocEnd
        window.press("secondary-end", cx);
        assert_eq!(
            view.read(cx).workspace.active().selection().head,
            Position::new(1, 11)
        );
        window.press(backspace_word, cx);
        assert_eq!(view.read(cx).workspace.active().blocks()[1].text, "gamma ");
        window.press("secondary-home", cx);
        window.press("delete", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].text,
            "lpha beta"
        );
        window.press(delete_word, cx);
        assert_eq!(view.read(cx).workspace.active().blocks()[0].text, " beta");

        // Open popover must block destructive editor actions.
        window.press("secondary-f", cx);
        assert_eq!(view.read(cx).popover_mode(), PopoverMode::Find);
        window.press("secondary-z", cx);
        window.press("delete", cx);
        assert_eq!(view.read(cx).workspace.active().blocks()[0].text, " beta");
        window.press("escape", cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn find_matches_skips_grapheme_splitting_and_sanitizers_hold(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, _controller) = make_shared_hermetic(dir.path());
    let (handle, view) = open_scratchpad_window(cx, shared, 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.workspace.active_mut().clear_slot();
            v.workspace.active_mut().paste_plain_text("e\u{301} ok");
            cx.notify();
        });
        window.render_frame(cx);
        // Searching bare "e" must not split the combining acute sequence "e\u{301}".
        assert!(
            view.read(cx)
                .workspace
                .active()
                .find_matches("e")
                .is_empty()
        );
        assert_eq!(view.read(cx).workspace.active().find_matches("ok").len(), 1);
    })
    .unwrap();

    // TabManifest cap & case-insensitive active_tab_id matching
    let many_tabs: Vec<scratchpad_storage::TabRecord> = (1..=300)
        .map(|i| scratchpad_storage::TabRecord {
            id: format!("tab-{i}"),
            title: Some(format!("T\u{202E}{i}")),
        })
        .collect();
    let manifest = scratchpad_storage::TabManifest {
        active_tab_id: "TAB-2".to_owned(),
        tabs: many_tabs,
        next_tab_seq: 301,
        ..Default::default()
    }
    .sanitized();
    assert_eq!(manifest.tabs.len(), 256);
    assert_eq!(manifest.active_tab_id, "tab-2");
    assert!(
        !manifest.tabs[0]
            .title
            .as_deref()
            .unwrap()
            .contains('\u{202E}')
    );

    // theme_catalog custom VS Code theme name sanitization
    let tdir = tempfile::tempdir().expect("theme tempdir");
    let long_bidi_name = format!("A\u{202E}B{}", "x".repeat(120));
    std::fs::write(
        tdir.path().join("bidi.json"),
        format!(
            r##"{{"name":"{long_bidi_name}","colors":{{"editor.background":"#111111","editor.foreground":"#eeeeee"}}}}"##
        ),
    )
    .unwrap();
    let loaded = scratchpad_app::theme_catalog::load_custom_themes_from_dir(tdir.path());
    assert_eq!(loaded.len(), 1);
    assert!(!loaded[0].label.contains('\u{202E}'));
    assert!(loaded[0].label.chars().count() <= 64);

    // manifest::is_allowed_update_url boundary, traversal, and port checks
    use scratchpad_platform::update::manifest::is_allowed_update_url;
    assert!(is_allowed_update_url(
        "https://github.com/aemreaydin/Scratchpad/releases/tag/v1.0.0",
        false
    ));
    assert!(!is_allowed_update_url(
        "HTTPS://github.com/aemreaydin/Scratchpad/releases/download/v1.0.0/app.exe",
        false
    ));
    assert!(!is_allowed_update_url(
        "https://github.com/aemreaydin/Scratchpad/releases-evil/tag/v1.0.0",
        false
    ));
    assert!(!is_allowed_update_url(
        "https://github.com/aemreaydin/Scratchpad/releases/../other",
        false
    ));
    assert!(!is_allowed_update_url(
        "https://github.com:8443/aemreaydin/Scratchpad/releases/tag/v1.0.0",
        false
    ));
    assert!(is_allowed_update_url(
        "https://github.com:443/aemreaydin/Scratchpad/releases/tag/v1.0.0",
        false
    ));
}

#[gpui_kit::test]
async fn section5_full_markdown_parity_e2e_workflow(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, _controller) = make_shared_hermetic(dir.path());
    let (handle, view) =
        open_scratchpad_window(cx, shared.clone(), 740.0, 520.0, false, None).await;

    cx.update_window(handle, |_, window, cx| {
        let md = [
            "#### Heading 4",
            "##### Heading 5",
            "###### Heading 6",
            "Setext Title",
            "===",
            "foo_bar_baz _italic_ __bold__ $x^2$ :smile: <span>raw</span> ![img](https://example.com/a.png) [ref][r]",
            "[r]: https://example.com/r",
            ">> nested quote",
            "> [!NOTE]",
            "> Callout body",
            "[^fn1]: Footnote para 1",
            "",
            "    Footnote para 2",
            "$$",
            "a^2 + b^2 = c^2",
            "$$",
            "<div>",
            "inert html",
            "</div>",
            "| Col A | Col B |",
            "| :--- | ---: |",
            "| 1 | 2 |",
            "hard break line  ",
            "next line",
        ]
        .join("\n");

        view.update(cx, |v, cx| {
            v.workspace.active_mut().paste_plain_text(&md);
            cx.notify();
        });
        window.render_frame(cx);

        let doc = view.read(cx).workspace.active();
        doc.assert_invariants();
        let ser = doc.to_markdown();
        assert_eq!(
            scratchpad_core::to_markdown(&scratchpad_core::from_markdown(&ser)),
            ser
        );
        let plain = doc.to_plain_text();
        assert!(plain.contains("[NOTE] Callout body"));
        assert!(plain.contains("Col A | Col B"));
        assert!(plain.contains("😄"));

        // Verify Heading4..6 keyboard shortcuts
        view.update(cx, |v, cx| {
            v.workspace.active_mut().set_cursor(Position::new(0, 0), false);
            cx.notify();
        });
        window.press("secondary-alt-5", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Heading(5)
        );
        window.press("secondary-alt-6", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Heading(6)
        );
        window.press("secondary-alt-4", cx);
        assert_eq!(
            view.read(cx).workspace.active().blocks()[0].kind,
            BlockKind::Heading(4)
        );
        view.read(cx).workspace.active().assert_invariants();

        // Verify GFM pipe table column alignment (Left, Center, Right) across header + inline code cells
        let tbl_md = "| Feature | Alignment | Status |\n| :--- | :---: | ---: |\n| Parser | Centered | **Done** |\n| Cell Editing (`Tab`) | Centered | _Verified_ |\n| Escaped Pipe \\| Literal | Centered | `100%` |";
        view.update(cx, |v, cx| {
            v.workspace.active_mut().select_all();
            v.workspace.active_mut().backspace();
            v.workspace.active_mut().paste_plain_text(tbl_md);
            cx.notify();
        });
        window.render_frame(cx);
        let snap = view.read(cx).last_layout.clone();
        assert_eq!(snap.blocks.len(), 4);
        for (row_idx, lob) in snap.blocks.iter().enumerate() {
            assert_eq!(lob.table_cells.len(), 3, "row {row_idx} should have 3 cells");
            let c0 = &lob.table_cells[0];
            let c1 = &lob.table_cells[1];
            let c2 = &lob.table_cells[2];
            // Left column starts at left padding with TextAlign::Left
            assert!(
                (f32::from(c0.text_origin.x - c0.cell_bounds.left()) - 10.0).abs() < 1.5,
                "row {row_idx} col 0 not left-aligned"
            );
            assert_eq!(c0.text_align, gpui_kit::TextAlign::Left);
            // Center column uses TextAlign::Center and centers caret rect
            assert_eq!(c1.text_align, gpui_kit::TextAlign::Center);
            let c1_w = f32::from(c1.rows[0].width());
            let c1_start = f32::from(
                snap.caret_bounds(Position::new(row_idx, c1.byte_start), LineAffinity::Downstream)
                    .unwrap()
                    .left(),
            );
            let c1_left_gap = c1_start - f32::from(c1.cell_bounds.left());
            let c1_right_gap = f32::from(c1.cell_bounds.right()) - (c1_start + c1_w);
            assert!(
                (c1_left_gap - c1_right_gap).abs() < 2.0,
                "row {row_idx} col 1 not centered: left_gap={c1_left_gap} right_gap={c1_right_gap}"
            );
            // Right column uses TextAlign::Right and aligns caret rect to right padding
            assert_eq!(c2.text_align, gpui_kit::TextAlign::Right);
            let c2_w = f32::from(c2.rows[0].width());
            let c2_start = f32::from(
                snap.caret_bounds(Position::new(row_idx, c2.byte_start), LineAffinity::Downstream)
                    .unwrap()
                    .left(),
            );
            let c2_right_gap = f32::from(c2.cell_bounds.right()) - (c2_start + c2_w);
            assert!(
                (c2_right_gap - 10.0).abs() < 2.0,
                "row {row_idx} col 2 not right-aligned: right_gap={c2_right_gap} c2_w={c2_w}"
            );
        }

        // Verify Up/Down VisualLayout preserves column inside TableRow
        let col2_row1_start = snap.blocks[1].table_cells[2].byte_start;
        let down = scratchpad_core::VisualLayout::visual_line_down(
            &snap,
            scratchpad_core::VisualCaret {
                position: Position::new(1, col2_row1_start),
                affinity: LineAffinity::Downstream,
            },
            None,
        )
        .expect("down from row 1 col 2");
        assert_eq!(down.0.position.block, 2);
        assert!(
            down.0.position.offset >= snap.blocks[2].table_cells[2].byte_start
                && down.0.position.offset <= snap.blocks[2].table_cells[2].byte_end,
            "visual_line_down should stay in column 2, got offset {}",
            down.0.position.offset
        );
    })
    .unwrap();
}

#[gpui_kit::test]
async fn sync_events_reload_tabs_settings_and_conflicts_without_stealing_focus(
    cx: &mut TestAppContext,
) {
    use scratchpad_storage::sync::{SyncEvent, SyncStatus};
    use scratchpad_storage::{PortableSettings, TabRecord};

    let dir = tempfile::tempdir().expect("tempdir");
    let (shared, controller) = make_shared_hermetic(dir.path());
    let (handle, view) =
        open_scratchpad_window(cx, shared.clone(), 620.0, 440.0, false, None).await;

    let initial_show_count = controller.show_count();
    cx.update_window(handle, |_, window, cx| {
        // 1. Live TabReloaded updates document without stealing OS focus.
        view.update(cx, |v, cx| {
            let active_id = v.workspace.active_tab_id().as_str().to_owned();
            v.apply_sync_event(
                SyncEvent::TabReloaded {
                    tab_id: active_id,
                    markdown: "# Synced From Machine B".to_owned(),
                    title: Some("Synced Note".to_owned()),
                    file: "Synced Note.md".to_owned(),
                },
                false,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(
            view.read(cx).workspace.active().to_markdown(),
            "# Synced From Machine B"
        );
        assert_eq!(controller.show_count(), initial_show_count);

        // 2. TabsReconciled adds a conflict copy tab while keeping the active tab intact.
        view.update(cx, |v, cx| {
            let active_id = v.workspace.active_tab_id().as_str().to_owned();
            v.apply_sync_event(
                SyncEvent::TabsReconciled {
                    tabs: vec![
                        (
                            TabRecord {
                                id: active_id.clone(),
                                title: Some("Synced Note".to_owned()),
                            },
                            "# Synced From Machine B".to_owned(),
                        ),
                        (
                            TabRecord {
                                id: "tab-2".to_owned(),
                                title: Some(
                                    "Synced Note.conflict-deadbeef-20270101-120000".to_owned(),
                                ),
                            },
                            "local offline copy".to_owned(),
                        ),
                    ],
                    active_tab_id: active_id,
                    vault_switched: false,
                },
                false,
                cx,
            );
            v.apply_sync_event(
                SyncEvent::ConflictCreated {
                    original_tab_id: "tab-1".to_owned(),
                    conflict_tab_id: "tab-2".to_owned(),
                    conflict_file: "Synced Note.conflict-deadbeef-20270101-120000.md".to_owned(),
                },
                false,
                cx,
            );
            v.apply_sync_event(
                SyncEvent::StatusChanged(SyncStatus::ConflictCount(1)),
                false,
                cx,
            );
        });
        assert_eq!(view.read(cx).workspace.tab_count(), 2);
        assert_eq!(view.read(cx).sync_status, SyncStatus::ConflictCount(1));

        // 3. SettingsReloaded updates portable theme/font while preserving local window_corner,
        // and polarity flips (dark -> paper -> ayu_dark) preserve exact Ayu Dark component colors.
        let prev_corner = shared.settings.lock().window_corner;
        view.update(cx, |v, cx| {
            v.apply_sync_event(
                SyncEvent::SettingsReloaded(PortableSettings {
                    theme_id: ThemeId::paper(),
                    font_size: 18.0,
                    ..PortableSettings::default()
                }),
                false,
                cx,
            );
        });
        assert_eq!(shared.settings.lock().theme_id, ThemeId::paper());
        assert_eq!(shared.settings.lock().font_size, 18.0);
        assert_eq!(shared.settings.lock().window_corner, prev_corner);
        assert_eq!(
            gpui_kit::component::Theme::global(cx).colors.background,
            scratchpad_app::theme::as_hsla(scratchpad_app::theme::Theme::paper().bg),
            "switching dark -> paper must apply Paper's exact background color"
        );

        let ayu_id = ThemeId::from_raw("ayu_dark");
        let ayu_bg =
            scratchpad_app::theme::as_hsla(scratchpad_app::theme::Theme::from_id(&ayu_id).bg);
        view.update(cx, |v, cx| {
            v.apply_sync_event(
                SyncEvent::SettingsReloaded(PortableSettings {
                    theme_id: ayu_id.clone(),
                    font_size: 18.0,
                    ..PortableSettings::default()
                }),
                false,
                cx,
            );
        });
        assert_eq!(
            gpui_kit::component::Theme::global(cx).colors.background,
            ayu_bg,
            "switching paper -> ayu_dark must preserve Ayu Dark's exact background color"
        );

        // 4. TabRemovedExternally removes the second tab cleanly.
        view.update(cx, |v, cx| {
            v.apply_sync_event(
                SyncEvent::TabRemovedExternally {
                    tab_id: "tab-2".to_owned(),
                },
                false,
                cx,
            );
        });
        assert_eq!(view.read(cx).workspace.tab_count(), 1);
    })
    .unwrap();
}
