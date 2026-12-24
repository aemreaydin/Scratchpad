use proptest::prelude::*;
use scratchpad_core::{
    BlockKind, InlineMarks, SlotDocument, TabId, WorkspaceState, from_markdown, to_markdown,
};
use scratchpad_storage::{StorageBackend, WorkspaceStorage};

fn extended_md_line() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("# Heading One".to_owned()),
        Just("## Heading Two".to_owned()),
        Just("- [ ] unchecked task".to_owned()),
        Just("- [x] checked task".to_owned()),
        Just("* [ ] star task".to_owned()),
        Just("+ [x] plus task".to_owned()),
        Just("Term\n: Definition line".to_owned()),
        Just("==mark== H~2~O x^2^ [link](https://example.com/a(b))".to_owned()),
        Just("Angle <https://example.org> and <user@example.org>".to_owned()),
        Just("Note ref[^1]\n[^1]: Footnote body".to_owned()),
        Just("```rust\nlet x = 1;\n```".to_owned()),
        Just("> blockquote text".to_owned()),
        Just("---".to_owned()),
        "[a-zA-Z0-9 _*~=^]{0,24}".prop_map(|s| s),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn extended_markdown_serialize_reload_reparse_is_idempotent(
        lines in prop::collection::vec(extended_md_line(), 1..12)
    ) {
        let input = lines.join("\n");
        let doc1 = SlotDocument::from_markdown(&input);
        doc1.assert_invariants();
        let md1 = doc1.to_markdown();

        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = WorkspaceStorage::open(dir.path()).expect("open");
        let id = store.active_tab_id().to_owned();
        store.commit_tab(&id, &md1).expect("commit");
        store.checkpoint_all().expect("checkpoint");
        drop(store);

        let reopened = WorkspaceStorage::open(dir.path()).expect("reopen");
        let loaded = reopened.load_tabs()[0].1.clone();
        let doc2 = SlotDocument::from_markdown(&loaded);
        doc2.assert_invariants();
        let md2 = doc2.to_markdown();
        prop_assert_eq!(md1, md2);
        prop_assert_eq!(to_markdown(&from_markdown(&loaded)), loaded);
    }

    #[test]
    fn workspace_multitab_invariants_survive_operations(
        ops in prop::collection::vec((0u8..5, 0usize..6), 1..25)
    ) {
        let mut ws = WorkspaceState::new();
        let mut next_seq = 2u64;
        for (op, arg) in ops {
            match op {
                0 => {
                    let id = TabId::from_seq(next_seq);
                    next_seq += 1;
                    ws.create_tab(id, None, "hello", true);
                }
                1 => {
                    let ix = arg % ws.tab_count();
                    let repl = TabId::from_seq(next_seq);
                    next_seq += 1;
                    ws.close_tab(ix, repl);
                }
                2 => {
                    let ix = arg % ws.tab_count();
                    ws.switch_tab(ix);
                }
                3 => {
                    let ix = arg % ws.tab_count();
                    let to = (arg + 1) % ws.tab_count();
                    ws.move_tab(ix, to);
                }
                _ => {
                    let ix = arg % ws.tab_count();
                    ws.rename_tab(ix, Some(format!("Tab {arg}")));
                }
            }
            ws.assert_invariants();
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    #[test]
    fn checked_edit_preserves_undo_near_doc_cap(
        extra_bytes in 1usize..512,
        op_kind in 0u8..3,
    ) {
        let mut doc = SlotDocument::new();
        let base_len = scratchpad_core::MAX_DOC_BYTES - 64;
        let base = "a".repeat(base_len);
        assert!(doc.insert_text(&base).mutated);
        doc.insert_text("tail");
        let before = doc.to_markdown();
        match op_kind {
            0 => {
                let over = "x".repeat(64 + extra_bytes);
                let out = doc.paste_plain_text(&over);
                prop_assert!(out.limit_exceeded);
                prop_assert_eq!(doc.to_markdown(), before);
            }
            1 => {
                let over = "y".repeat(64 + extra_bytes);
                let out = doc.insert_text(&over);
                prop_assert!(out.limit_exceeded);
                prop_assert_eq!(doc.to_markdown(), before);
            }
            _ => {
                let mut url_doc = SlotDocument::new();
                let url_base = "a".repeat(scratchpad_core::MAX_DOC_BYTES - 20);
                assert!(url_doc.insert_text(&url_base).mutated);
                url_doc.select_all();
                let out = url_doc.toggle_mark_checked(InlineMarks::BOLD);
                prop_assert!(out.mutated || out.limit_exceeded);
                prop_assert!(url_doc.undo());
                prop_assert_eq!(&url_doc.blocks()[0].kind, &BlockKind::Paragraph);
                return Ok(());
            }
        }
        prop_assert!(doc.undo());
        prop_assert_eq!(&doc.blocks()[0].kind, &BlockKind::Paragraph);
    }
}
