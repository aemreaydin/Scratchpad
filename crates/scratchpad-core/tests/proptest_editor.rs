use proptest::prelude::*;
use scratchpad_core::{
    Block, BlockKind, DEFAULT_NEW_TAB_TITLE, InlineMarks, LineAffinity, Position, SlotDocument,
    TabId, VisualCaret, VisualLayout, WorkspaceState, derive_tab_title, derive_tab_title_truncated,
    from_markdown, to_markdown,
};

#[derive(Debug, Clone)]
enum Op {
    Insert(String),
    PastePlain(String),
    Newline,
    SoftBreak,
    Backspace,
    Delete,
    BackspaceWord,
    DeleteWord,
    MoveLeft(bool),
    MoveRight(bool),
    MoveWordLeft(bool),
    MoveWordRight(bool),
    MoveUp(bool),
    MoveDown(bool),
    LineStart(bool),
    LineEnd(bool),
    DocStart(bool),
    DocEnd(bool),
    SelectAll,
    ToggleMark(u8),
    ClearFormatting,
    ApplyLink(String),
    ToggleBlock(u8),
    ToggleChecklist,
    Indent,
    Outdent,
    MoveLineUp,
    MoveLineDown,
    DeleteLine,
    ImeMark(String),
    ImeCommit(String),
    Undo,
    Redo,
    ClearSlot,
}

fn op_strategy() -> impl Strategy<Value = Op> {
    let text_samples = prop_oneof![
        Just("a".to_owned()),
        Just(" ".to_owned()),
        Just("hello ".to_owned()),
        Just("# ".to_owned()),
        Just("## ".to_owned()),
        Just("- ".to_owned()),
        Just("- [ ] ".to_owned()),
        Just("1. ".to_owned()),
        Just("> ".to_owned()),
        Just("---".to_owned()),
        Just("**bold**".to_owned()),
        Just("*ital*".to_owned()),
        Just("~~cut~~".to_owned()),
        Just("`code`".to_owned()),
        Just("[docs](https://example.com)".to_owned()),
        Just("https://rust-lang.org ".to_owned()),
        Just("café 👨‍👩‍👧‍👦 日本語 👍🏽".to_owned()),
        Just("line1\r\nline2\nline3".to_owned()),
        Just("\\*escaped\\*".to_owned()),
    ];

    prop_oneof![
        8 => text_samples.clone().prop_map(Op::Insert),
        2 => text_samples.clone().prop_map(Op::PastePlain),
        3 => Just(Op::Newline),
        1 => Just(Op::SoftBreak),
        4 => Just(Op::Backspace),
        3 => Just(Op::Delete),
        2 => Just(Op::BackspaceWord),
        2 => Just(Op::DeleteWord),
        3 => any::<bool>().prop_map(Op::MoveLeft),
        3 => any::<bool>().prop_map(Op::MoveRight),
        2 => any::<bool>().prop_map(Op::MoveWordLeft),
        2 => any::<bool>().prop_map(Op::MoveWordRight),
        2 => any::<bool>().prop_map(Op::MoveUp),
        2 => any::<bool>().prop_map(Op::MoveDown),
        1 => any::<bool>().prop_map(Op::LineStart),
        1 => any::<bool>().prop_map(Op::LineEnd),
        1 => any::<bool>().prop_map(Op::DocStart),
        1 => any::<bool>().prop_map(Op::DocEnd),
        1 => Just(Op::SelectAll),
        3 => (0u8..4).prop_map(Op::ToggleMark),
        1 => Just(Op::ClearFormatting),
        1 => Just(Op::ApplyLink("https://example.org/a(b)".to_owned())),
        2 => (0u8..6).prop_map(Op::ToggleBlock),
        2 => Just(Op::ToggleChecklist),
        1 => Just(Op::Indent),
        1 => Just(Op::Outdent),
        1 => Just(Op::MoveLineUp),
        1 => Just(Op::MoveLineDown),
        1 => Just(Op::DeleteLine),
        1 => Just(Op::ImeMark("にほんご".to_owned())),
        1 => Just(Op::ImeCommit("日本語".to_owned())),
        3 => Just(Op::Undo),
        2 => Just(Op::Redo),
        1 => Just(Op::ClearSlot),
    ]
}

fn apply_op(doc: &mut SlotDocument, op: &Op) {
    match op {
        Op::Insert(s) => {
            doc.insert_text(s);
        }
        Op::PastePlain(s) => {
            doc.paste_plain_text(s);
        }
        Op::Newline => {
            doc.insert_newline();
        }
        Op::SoftBreak => {
            doc.insert_soft_break();
        }
        Op::Backspace => {
            doc.backspace();
        }
        Op::Delete => {
            doc.delete();
        }
        Op::BackspaceWord => {
            doc.backspace_word();
        }
        Op::DeleteWord => {
            doc.delete_word();
        }
        Op::MoveLeft(e) => doc.move_left(*e),
        Op::MoveRight(e) => doc.move_right(*e),
        Op::MoveWordLeft(e) => doc.move_word_left(*e),
        Op::MoveWordRight(e) => doc.move_word_right(*e),
        Op::MoveUp(e) => doc.move_up(*e),
        Op::MoveDown(e) => doc.move_down(*e),
        Op::LineStart(e) => doc.move_line_start(*e),
        Op::LineEnd(e) => doc.move_line_end(*e),
        Op::DocStart(e) => doc.move_doc_start(*e),
        Op::DocEnd(e) => doc.move_doc_end(*e),
        Op::SelectAll => doc.select_all(),
        Op::ToggleMark(k) => {
            let m = match k {
                0 => InlineMarks::BOLD,
                1 => InlineMarks::ITALIC,
                2 => InlineMarks::STRIKETHROUGH,
                _ => InlineMarks::CODE,
            };
            doc.toggle_mark(m);
        }
        Op::ClearFormatting => {
            doc.clear_inline_formatting();
        }
        Op::ApplyLink(url) => {
            doc.apply_link(url);
        }
        Op::ToggleBlock(k) => {
            let kind = match k {
                0 => BlockKind::Heading(1),
                1 => BlockKind::Heading(2),
                2 => BlockKind::Heading(3),
                3 => BlockKind::BulletList { indent: 0 },
                4 => BlockKind::NumberedList { indent: 0 },
                _ => BlockKind::Checklist {
                    indent: 0,
                    checked: false,
                },
            };
            doc.toggle_block_kind(kind);
        }
        Op::ToggleChecklist => {
            doc.toggle_checklist_checked();
        }
        Op::Indent => {
            doc.indent();
        }
        Op::Outdent => {
            doc.outdent();
        }
        Op::MoveLineUp => {
            doc.move_line_up();
        }
        Op::MoveLineDown => {
            doc.move_line_down();
        }
        Op::DeleteLine => {
            doc.delete_current_line();
        }
        Op::ImeMark(s) => {
            doc.replace_and_mark_global_utf16_range(None, s, None);
        }
        Op::ImeCommit(s) => {
            doc.replace_global_utf16_range(None, s);
        }
        Op::Undo => {
            doc.undo();
        }
        Op::Redo => {
            doc.redo();
        }
        Op::ClearSlot => {
            doc.clear_slot();
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 10_000,
        max_shrink_iters: 256,
        .. ProptestConfig::default()
    })]

    #[test]
    fn fuzz_10000_edit_sequences_preserve_invariants_and_roundtrip(
        ops in prop::collection::vec(op_strategy(), 1..40)
    ) {
        let mut doc = SlotDocument::new();
        for op in &ops {
            apply_op(&mut doc, op);
            doc.assert_invariants();
        }

        // Lossless Markdown round-trip check
        let md1 = doc.to_markdown();
        let reparsed = from_markdown(&md1);
        let md2 = to_markdown(&reparsed);
        prop_assert_eq!(md1, md2);

        // UTF-16 <-> Position round-trip at caret
        let (sel_u16, _) = doc.global_utf16_selection();
        let roundtrip_start = doc.global_utf16_to_pos(sel_u16.start);
        let roundtrip_end = doc.global_utf16_to_pos(sel_u16.end);
        let (ord_s, ord_e) = doc.selection().ordered();
        prop_assert_eq!(roundtrip_start, ord_s);
        prop_assert_eq!(roundtrip_end, ord_e);
    }
}

#[test]
fn atomic_markdown_trigger_undo_reverts_to_literal_syntax() {
    let mut doc = SlotDocument::new();
    doc.insert_text("#");
    doc.insert_text(" ");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Heading(1));
    assert_eq!(doc.blocks()[0].text, "");

    // First undo reverts H1 transform back to literal "# "
    assert!(doc.undo());
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[0].text, "# ");

    // Second undo removes the trailing space
    assert!(doc.undo());
    assert_eq!(doc.blocks()[0].text, "#");
}

#[test]
fn paste_url_over_selection_wraps_as_link() {
    let mut doc = SlotDocument::new();
    doc.insert_text("click here");
    doc.select_all();
    let res = doc.paste_plain_text("https://gpui.rs");
    assert!(res.mutated);
    assert_eq!(doc.blocks()[0].text, "click here");
    assert_eq!(doc.blocks()[0].link_at(2), Some("https://gpui.rs"));
    assert_eq!(doc.to_markdown(), "[click here](https://gpui.rs)");
}

#[test]
fn checklist_toggle_and_find_matches_work() {
    let mut doc = SlotDocument::new();
    doc.insert_text("- [ ] ");
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: false
        }
    );
    doc.insert_text("Ship Scratchpad v1");
    assert!(doc.toggle_checklist_checked());
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: true
        }
    );
    let hits = doc.find_matches("scratchpad");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].block, 0);
    assert_eq!(&doc.blocks()[0].text[hits[0].range.clone()], "Scratchpad");
}

#[test]
fn tab_title_derivation_handles_headings_whitespace_empty_and_unicode() {
    assert_eq!(derive_tab_title(&from_markdown("")), DEFAULT_NEW_TAB_TITLE);
    assert_eq!(
        derive_tab_title(&from_markdown("   \n\n\t  ")),
        DEFAULT_NEW_TAB_TITLE
    );
    assert_eq!(
        derive_tab_title(&from_markdown("---\n\n---")),
        DEFAULT_NEW_TAB_TITLE
    );

    // Leading blank blocks + empty heading fall through to first non-empty heading.
    let md = "\n\n#   \n\nIntro paragraph\n\n## **Actual**\t\t`Title`  ";
    assert_eq!(derive_tab_title(&from_markdown(md)), "Actual Title");

    // Non-heading note remains "Untitled" until a heading is added or the tab is manually renamed.
    let plain = "\n\nFirst *note* line\nSecond line";
    assert_eq!(
        derive_tab_title(&from_markdown(plain)),
        DEFAULT_NEW_TAB_TITLE
    );

    // Empty heading without another heading stays "Untitled" instead of pulling body text.
    let empty_h = "#    \nBody fallback";
    assert_eq!(
        derive_tab_title(&from_markdown(empty_h)),
        DEFAULT_NEW_TAB_TITLE
    );

    // Grapheme-safe truncation on CJK, combining marks, and ZWJ emoji.
    let unicode = "# 👨‍👩‍👧‍👦 e\u{0301} 日本語テスト headings";
    let trunc = derive_tab_title_truncated(&from_markdown(unicode), 5);
    assert!(trunc.ends_with('…'));
    assert!(
        unicode_segmentation::UnicodeSegmentation::graphemes(trunc.as_str(), true).count() == 5
    );
}

#[derive(Debug, Clone)]
enum TabOp {
    Create {
        title: Option<String>,
        body: String,
        activate: bool,
    },
    Close(usize),
    CloseActive,
    Rename {
        idx: usize,
        title: Option<String>,
    },
    Move {
        from: usize,
        to: usize,
    },
    Switch(usize),
    Next,
    Prev,
    EditActive(String),
    Reload,
}

fn tab_op_strategy() -> impl Strategy<Value = TabOp> {
    let title_opt = prop_oneof![
        Just(None),
        Just(Some("".to_owned())),
        Just(Some("   ".to_owned())),
        Just(Some("Work Notes".to_owned())),
        Just(Some("Café 🚀".to_owned())),
    ];
    let body_opt = prop_oneof![
        Just("".to_owned()),
        Just("# Heading\n- item".to_owned()),
        Just("plain line".to_owned()),
        Just("日本語テキスト".to_owned()),
    ];
    prop_oneof![
        3 => (title_opt.clone(), body_opt.clone(), any::<bool>())
            .prop_map(|(title, body, activate)| TabOp::Create { title, body, activate }),
        2 => (0usize..16).prop_map(TabOp::Close),
        2 => Just(TabOp::CloseActive),
        2 => (0usize..16, title_opt).prop_map(|(idx, title)| TabOp::Rename { idx, title }),
        2 => (0usize..16, 0usize..16).prop_map(|(from, to)| TabOp::Move { from, to }),
        2 => (0usize..16).prop_map(TabOp::Switch),
        1 => Just(TabOp::Next),
        1 => Just(TabOp::Prev),
        2 => body_opt.prop_map(TabOp::EditActive),
        1 => Just(TabOp::Reload),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 2_000,
        max_shrink_iters: 128,
        .. ProptestConfig::default()
    })]

    #[test]
    fn dynamic_tab_state_machine_preserves_invariants_and_reload_fidelity(
        ops in prop::collection::vec(tab_op_strategy(), 1..40)
    ) {
        let mut ws = WorkspaceState::new();
        let mut next_seq = 2u64;
        ws.assert_invariants();

        for op in ops {
            match op {
                TabOp::Create { title, body, activate } => {
                    let prev_active = ws.active_tab_id().clone();
                    let id = TabId::from_seq(next_seq);
                    next_seq += 1;
                    let created = ws.create_tab(id.clone(), title, &body, activate).unwrap();
                    if activate {
                        prop_assert_eq!(ws.active_tab_index(), created);
                        prop_assert_eq!(ws.active_tab_id(), &id);
                    } else {
                        prop_assert_eq!(ws.active_tab_id(), &prev_active);
                    }
                }
                TabOp::Close(raw_idx) => {
                    if ws.tab_count() > 0 {
                        let idx = raw_idx % ws.tab_count();
                        let prev_len = ws.tab_count();
                        let repl = TabId::from_seq(next_seq);
                        let outcome = ws.close_tab(idx, repl.clone()).unwrap();
                        if prev_len == 1 {
                            next_seq += 1;
                            prop_assert_eq!(ws.tab_count(), 1);
                            prop_assert_eq!(outcome.replacement_created.as_ref(), Some(&repl));
                            prop_assert_eq!(ws.active_tab_id(), &repl);
                        } else {
                            prop_assert_eq!(ws.tab_count(), prev_len - 1);
                            prop_assert!(outcome.replacement_created.is_none());
                            prop_assert!(ws.index_of_id(&outcome.closed_id).is_none());
                        }
                    }
                }
                TabOp::CloseActive => {
                    let idx = ws.active_tab_index();
                    let prev_len = ws.tab_count();
                    let repl = TabId::from_seq(next_seq);
                    let outcome = ws.close_tab(idx, repl.clone()).unwrap();
                    if prev_len == 1 {
                        next_seq += 1;
                        prop_assert_eq!(ws.tab_count(), 1);
                        prop_assert_eq!(ws.active_tab_id(), &repl);
                    } else {
                        prop_assert_eq!(ws.tab_count(), prev_len - 1);
                        prop_assert!(ws.index_of_id(&outcome.closed_id).is_none());
                    }
                }
                TabOp::Rename { idx, title } => {
                    if ws.tab_count() > 0 {
                        let i = idx % ws.tab_count();
                        ws.rename_tab(i, title);
                    }
                }
                TabOp::Move { from, to } => {
                    let len = ws.tab_count();
                    let active_id = ws.active_tab_id().clone();
                    ws.move_tab(from % len, to % len);
                    // Active tab identity must survive reordering.
                    prop_assert_eq!(ws.active_tab_id(), &active_id);
                }
                TabOp::Switch(idx) => {
                    let len = ws.tab_count();
                    ws.switch_tab(idx % len);
                }
                TabOp::Next => {
                    ws.next_tab();
                }
                TabOp::Prev => {
                    ws.prev_tab();
                }
                TabOp::EditActive(s) => {
                    ws.active_mut().insert_text(&s);
                }
                TabOp::Reload => {
                    let snapshot: Vec<(TabId, Option<String>, String)> = ws
                        .tabs()
                        .iter()
                        .map(|t| (t.id.clone(), t.custom_title.clone(), t.doc.to_markdown()))
                        .collect();
                    let active_id = ws.active_tab_id().clone();
                    let reloaded = WorkspaceState::from_tabs(snapshot.clone(), Some(&active_id));
                    reloaded.assert_invariants();
                    prop_assert_eq!(reloaded.tab_count(), ws.tab_count());
                    prop_assert_eq!(reloaded.active_tab_id(), &active_id);
                    for (idx, (id, title, md)) in snapshot.iter().enumerate() {
                        prop_assert_eq!(&reloaded.tabs()[idx].id, id);
                        prop_assert_eq!(&reloaded.tabs()[idx].custom_title, title);
                        prop_assert_eq!(&reloaded.tabs()[idx].doc.to_markdown(), md);
                    }
                    ws = reloaded;
                }
            }
            ws.assert_invariants();
        }
    }
}

#[test]
fn tab_id_rejects_unsafe_names_and_duplicates() {
    for bad in [
        "",
        "..",
        "../evil",
        "a/b",
        "a\\b",
        "CON",
        "nul",
        "meta",
        "manifest",
        "tab\0x",
        "tab space",
    ] {
        assert!(!TabId::is_safe(bad), "expected unsafe: {bad:?}");
    }
    assert!(TabId::is_safe("tab-1"));
    assert!(TabId::is_safe("tab_42"));

    let mut ws = WorkspaceState::from_tabs(
        vec![
            (TabId("tab-1".into()), None, "one".into()),
            (TabId("tab-1".into()), None, "dup".into()),
            (TabId("../bad".into()), None, "evil".into()),
            (TabId("tab-2".into()), Some("Custom".into()), "two".into()),
        ],
        Some(&TabId("tab-2".into())),
    );
    ws.assert_invariants();
    assert_eq!(ws.tab_count(), 2);
    assert_eq!(ws.active_tab_id().as_str(), "tab-2");
    assert_eq!(ws.tab_title(1), "Custom");
    assert!(
        ws.create_tab(TabId("tab-1".into()), None, "dup", true)
            .is_none()
    );
}

#[test]
fn visual_line_navigation_preserves_sticky_x_and_affinity() {
    struct FakeLayout;
    impl VisualLayout for FakeLayout {
        fn visual_line_up(
            &self,
            caret: VisualCaret,
            target_x: Option<f32>,
        ) -> Option<(VisualCaret, f32)> {
            let cur_x = caret.position.offset as f32 * 10.0;
            let want = target_x.unwrap_or(cur_x);
            if caret.position.block == 0 && caret.position.offset < 10 {
                return None;
            }
            if caret.position.block == 0 {
                let off = (want / 10.0).round() as usize;
                return Some((
                    VisualCaret {
                        position: Position::new(0, off.min(10)),
                        affinity: if off == 10 {
                            LineAffinity::Upstream
                        } else {
                            LineAffinity::Downstream
                        },
                    },
                    cur_x,
                ));
            }
            Some((
                VisualCaret {
                    position: Position::new(0, 12),
                    affinity: LineAffinity::Downstream,
                },
                cur_x,
            ))
        }

        fn visual_line_down(
            &self,
            caret: VisualCaret,
            target_x: Option<f32>,
        ) -> Option<(VisualCaret, f32)> {
            let cur_x = caret.position.offset as f32 * 10.0;
            let want = target_x.unwrap_or(cur_x);
            if caret.position.block == 0 && caret.position.offset >= 10 {
                let off = (want / 10.0).round() as usize;
                return Some((
                    VisualCaret {
                        position: Position::new(1, off.min(2)),
                        affinity: LineAffinity::Downstream,
                    },
                    cur_x,
                ));
            }
            None
        }

        fn visual_line_start(&self, caret: VisualCaret) -> VisualCaret {
            VisualCaret {
                position: Position::new(caret.position.block, 10),
                affinity: LineAffinity::Downstream,
            }
        }

        fn visual_line_end(&self, caret: VisualCaret) -> VisualCaret {
            VisualCaret {
                position: Position::new(caret.position.block, 10),
                affinity: LineAffinity::Upstream,
            }
        }
    }

    let layout = FakeLayout;
    let mut doc = SlotDocument::from_markdown("0123456789abcdefgh\nhi");
    doc.set_cursor(Position::new(0, 14), false);
    doc.move_down_visual(false, &layout);
    assert_eq!(doc.selection().head, Position::new(1, 2));
    assert_eq!(doc.preferred_x(), Some(140.0));

    doc.move_line_start_visual(false, &layout);
    assert_eq!(doc.caret_affinity(), LineAffinity::Downstream);
    assert_eq!(doc.preferred_x(), None);

    doc.move_line_end_visual(false, &layout);
    assert_eq!(doc.caret_affinity(), LineAffinity::Upstream);
    assert_eq!(doc.preferred_x(), None);

    doc.move_up_visual(false, &layout);
    assert_eq!(doc.selection().head, Position::new(0, 12));
    assert_eq!(doc.preferred_x(), Some(20.0));

    doc.move_left(false);
    assert_eq!(doc.preferred_x(), None);
}

#[test]
fn fenced_code_block_round_trips_and_suppresses_triggers() {
    let md = "Intro\n```rust\n# not heading\n- **not bold**\nfn main() {}\n```\nAfter";
    let blocks = from_markdown(md);
    assert_eq!(blocks.len(), 5);
    assert_eq!(
        blocks[1].kind,
        BlockKind::CodeBlock {
            language: Some("rust".to_owned())
        }
    );
    assert_eq!(blocks[1].text, "# not heading");
    assert_eq!(blocks[2].text, "- **not bold**");
    assert!(blocks[2].spans.is_empty());
    assert_eq!(blocks[3].text, "fn main() {}");
    assert_eq!(to_markdown(&blocks), md);

    // Nested triple backticks use a longer fence on serialize.
    let nested = vec![
        Block::new(
            BlockKind::CodeBlock {
                language: Some("md".to_owned()),
            },
            "```js",
        ),
        Block::new(
            BlockKind::CodeBlock {
                language: Some("md".to_owned()),
            },
            "let x = 1;",
        ),
        Block::new(
            BlockKind::CodeBlock {
                language: Some("md".to_owned()),
            },
            "```",
        ),
    ];
    let ser = to_markdown(&nested);
    assert!(ser.starts_with("````md\n"));
    assert!(ser.ends_with("\n````"));
    assert_eq!(from_markdown(&ser), nested);

    // Empty fenced block round-trips.
    let empty_md = "```\n\n```";
    let empty_blocks = from_markdown(empty_md);
    assert_eq!(
        empty_blocks,
        vec![Block::new(BlockKind::CodeBlock { language: None }, "")]
    );
    assert_eq!(to_markdown(&empty_blocks), empty_md);

    // Live trigger: ```rust + Enter enters CodeBlock; Undo reverts; ``` + Enter exits.
    let mut doc = SlotDocument::new();
    doc.insert_text("```rust");
    assert!(doc.insert_newline().trigger_fired);
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::CodeBlock {
            language: Some("rust".to_owned())
        }
    );
    assert!(doc.undo());
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[0].text, "```rust");

    assert!(doc.insert_newline().trigger_fired);
    doc.insert_text("# stay literal **hi** ");
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::CodeBlock {
            language: Some("rust".to_owned())
        }
    );
    assert!(doc.blocks()[0].spans.is_empty());
    doc.insert_newline();
    assert_eq!(
        doc.blocks()[1].kind,
        BlockKind::CodeBlock {
            language: Some("rust".to_owned())
        }
    );
    doc.insert_text("```");
    assert!(doc.insert_newline().trigger_fired);
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[1].text, "");
}

#[test]
fn paragraph_code_fence_prefix_round_trips_and_reopens_cleanly() {
    let para = vec![Block::paragraph("```rust")];
    let md = to_markdown(&para);
    assert_eq!(md, "\\```rust");

    let reloaded = from_markdown(&md);
    assert_eq!(reloaded, para);
    assert_eq!(to_markdown(&reloaded), md);

    // Re-opening via Enter turns the reloaded paragraph back into a fenced rust block.
    let mut doc = SlotDocument::from_markdown(&md);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[0].text, "```rust");
    doc.move_line_end(false);
    assert!(doc.insert_newline().trigger_fired);
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::CodeBlock {
            language: Some("rust".to_owned())
        }
    );
    let reopened_md = doc.to_markdown();
    assert_eq!(reopened_md, "```rust\n\n```");
    assert_eq!(
        from_markdown(&reopened_md),
        vec![Block::new(
            BlockKind::CodeBlock {
                language: Some("rust".to_owned())
            },
            ""
        )]
    );

    // Legacy triple-escaped WAL lines (`\`\`\`rust`) still reload cleanly as literal text.
    let legacy = from_markdown("\\`\\`\\`rust");
    assert_eq!(legacy, para);

    // Paired triple backticks remain escaped so they never parse as inline code spans.
    let paired = vec![Block::paragraph("```foo```")];
    let paired_md = to_markdown(&paired);
    assert_eq!(from_markdown(&paired_md), paired);
    assert!(!paired_md.starts_with("\\```foo```"));

    // Tilde fence prefixes use the same single-backslash rule.
    let tilde = vec![Block::paragraph("~~~cpp")];
    assert_eq!(to_markdown(&tilde), "\\~~~cpp");
    assert_eq!(from_markdown(&to_markdown(&tilde)), tilde);

    // Trailing markdown markers after an unclosed fence stay escaped and round-trip.
    let mixed = vec![Block::paragraph("```rust **bold**")];
    let mixed_md = to_markdown(&mixed);
    assert_eq!(mixed_md, "\\```rust \\*\\*bold\\*\\*");
    assert_eq!(from_markdown(&mixed_md), mixed);

    // Escaped multibyte UTF-8 characters inside emphasis/strikethrough never panic.
    for sample in [
        "**\\é**",
        "~~\\é~~",
        "*\\é*",
        "**\\🦀**",
        "~~\\\u{200d}~~",
        "*\\\u{301}*",
    ] {
        let parsed = from_markdown(sample);
        assert_eq!(
            to_markdown(&from_markdown(&to_markdown(&parsed))),
            to_markdown(&parsed)
        );
    }

    // Styled paragraphs starting with `* ` round-trip cleanly without turning `* ` into italic.
    let star_para = vec![Block {
        kind: BlockKind::Paragraph,
        text: "* cpp`".to_owned(),
        spans: vec![scratchpad_core::InlineSpan {
            range: 5..6,
            marks: InlineMarks::ITALIC,
            link: None,
        }],
        word_count: 2,
        char_count: 6,
    }];
    let star_md = to_markdown(&star_para);
    let star_reloaded = from_markdown(&star_md);
    assert_eq!(to_markdown(&star_reloaded), star_md);
    assert_eq!(star_reloaded[0].text, star_para[0].text);

    // Tilde fences containing backticks in the info string stay idempotent across round-trips.
    let tilde_bt = from_markdown("~~~``");
    let tilde_bt_md = to_markdown(&tilde_bt);
    assert_eq!(from_markdown(&tilde_bt_md), tilde_bt);
}

#[test]
fn outdent_clears_ime_marked_range_without_panicking() {
    let mut doc = SlotDocument::new();
    doc.indent();
    doc.replace_and_mark_global_utf16_range(None, "にほんご", None);
    doc.outdent();
    doc.replace_and_mark_global_utf16_range(None, "にほんご", None);
    doc.assert_invariants();
    assert_eq!(doc.blocks()[0].text, "にほんごにほんご");
}

#[test]
fn select_all_delete_resets_heading_to_empty_paragraph_and_retrigger_strips_hashes() {
    // Select-all + Backspace on a heading resets the document to a clean empty paragraph.
    let mut doc = SlotDocument::from_markdown("# Old Title\nBody");
    doc.select_all();
    doc.backspace();
    assert_eq!(doc.blocks().len(), 1);
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert!(doc.is_empty());

    // Select-all + Delete behaves the same way.
    let mut doc2 = SlotDocument::from_markdown("# Title");
    doc2.select_all();
    doc2.delete();
    assert_eq!(doc2.blocks()[0].kind, BlockKind::Paragraph);
    assert!(doc2.is_empty());

    // Word-backspace on a single-word heading preserves the Heading kind so retyping stays a heading.
    let mut doc3 = SlotDocument::from_markdown("# Title");
    doc3.move_doc_end(false);
    doc3.backspace_word();
    assert_eq!(doc3.blocks()[0].kind, BlockKind::Heading(1));
    assert_eq!(doc3.blocks()[0].text, "");

    // Typing "# Sample" into an already-empty Heading strips "# " instead of storing literal "# Sample".
    doc3.insert_text("#");
    let triggered = doc3.insert_text(" ");
    assert!(triggered.trigger_fired);
    assert_eq!(doc3.blocks()[0].kind, BlockKind::Heading(1));
    assert_eq!(doc3.blocks()[0].text, "");
    doc3.insert_text("Sample");
    assert_eq!(doc3.blocks()[0].text, "Sample");
    assert_eq!(doc3.to_markdown(), "# Sample");

    // Re-triggering with "## " inside a Heading switches level and supports 1-step Undo.
    let mut doc4 = SlotDocument::from_markdown("# ");
    doc4.insert_text("##");
    assert!(doc4.insert_text(" ").trigger_fired);
    assert_eq!(doc4.blocks()[0].kind, BlockKind::Heading(2));
    assert_eq!(doc4.blocks()[0].text, "");
    assert!(doc4.undo());
    assert_eq!(doc4.blocks()[0].kind, BlockKind::Heading(1));
    assert_eq!(doc4.blocks()[0].text, "## ");
}
