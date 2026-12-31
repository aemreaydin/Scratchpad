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
        Just("#### ".to_owned()),
        Just("###### ".to_owned()),
        Just("- ".to_owned()),
        Just("- [ ] ".to_owned()),
        Just("1. ".to_owned()),
        Just("> ".to_owned()),
        Just(">> ".to_owned()),
        Just("> [!NOTE] ".to_owned()),
        Just("---".to_owned()),
        Just("***".to_owned()),
        Just("**bold**".to_owned()),
        Just("__dunder__".to_owned()),
        Just("*ital*".to_owned()),
        Just("_under_".to_owned()),
        Just("foo_bar_baz".to_owned()),
        Just("~~cut~~".to_owned()),
        Just("`code`".to_owned()),
        Just("==hi==".to_owned()),
        Just("~2~".to_owned()),
        Just("^2^".to_owned()),
        Just("$x^2$".to_owned()),
        Just("$$".to_owned()),
        Just(":smile:".to_owned()),
        Just("![pic](https://example.com/a.png)".to_owned()),
        Just("<span>hi</span>".to_owned()),
        Just("| a | b |\n| --- | --- |\n| 1 | 2 |".to_owned()),
        Just("[r]: https://example.com\n[go][r]".to_owned()),
        Just("    indented".to_owned()),
        Just("[^1]".to_owned()),
        Just("[^1]: ".to_owned()),
        Just(": ".to_owned()),
        Just("```".to_owned()),
        Just("<https://example.com>".to_owned()),
        Just("[docs](https://example.com)".to_owned()),
        Just("https://rust-lang.org ".to_owned()),
        Just("café 👨‍👩‍👧‍👦 日本語 👍🏽".to_owned()),
        Just("line1  \nline2\r\nline3".to_owned()),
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
        3 => (0u8..9).prop_map(Op::ToggleMark),
        1 => Just(Op::ClearFormatting),
        1 => Just(Op::ApplyLink("https://example.org/a(b)".to_owned())),
        2 => (0u8..12).prop_map(Op::ToggleBlock),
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
                3 => InlineMarks::CODE,
                4 => InlineMarks::HIGHLIGHT,
                5 => InlineMarks::SUBSCRIPT,
                6 => InlineMarks::SUPERSCRIPT,
                7 => InlineMarks::MATH,
                _ => InlineMarks::RAW_HTML,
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
                5 => BlockKind::Checklist {
                    indent: 0,
                    checked: false,
                },
                6 => BlockKind::Heading(4),
                7 => BlockKind::Heading(6),
                8 => BlockKind::Blockquote { depth: 2 },
                9 => BlockKind::Callout {
                    kind: scratchpad_core::CalloutKind::Note,
                },
                10 => BlockKind::MathBlock,
                _ => BlockKind::DefinitionDesc,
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
    let mut sp_blk = Block::paragraph("* cpp`");
    sp_blk.spans = vec![scratchpad_core::InlineSpan::new(
        5..6,
        InlineMarks::ITALIC,
        None,
    )];
    let star_para = vec![sp_blk];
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

#[test]
fn word_boundaries_and_double_click_preserve_full_string_context() {
    use scratchpad_core::model::{next_word_boundary, prev_word_boundary, word_range_at};

    assert_eq!(word_range_at("", 0), (0, 0));
    assert_eq!(prev_word_boundary("", 0), 0);
    assert_eq!(next_word_boundary("", 0), 0);

    let cases = [
        ("hello foo_bar world", 7, "foo_bar"),
        ("hello foo_bar world", 6, "foo_bar"),
        ("hello foo_bar world", 13, "foo_bar"),
        ("price 123.45 USD", 8, "123.45"),
        ("price 123.45 USD", 10, "123.45"),
        ("visit example.com now", 10, "example.com"),
        ("wait...   next", 5, "..."),
        ("wait...   next", 8, "   "),
        ("café 👨‍👩‍👧‍👦 👍🏽", 0, "café"),
    ];
    for (s, off, expected) in cases {
        let (lo, hi) = word_range_at(s, off);
        assert_eq!(&s[lo..hi], expected, "sample={s:?} off={off}");
    }

    // Full-string UAX #29 parity inside decimal number and dotted domain.
    assert_eq!(prev_word_boundary("a 123.45 b", 6), 2);
    assert_eq!(next_word_boundary("a 123.45 b", 5), 8);
    assert_eq!(prev_word_boundary("x example.com y", 10), 2);
    assert_eq!(next_word_boundary("x example.com y", 9), 13);
}

#[test]
fn hit_region_cursor_mapping_and_multi_click_state_machine() {
    use scratchpad_core::{
        CancelReason, EditorCursor, EditorHitRegion, PointerDownInput, PointerGestureMachine,
        PointerTarget, SelectGranularity,
    };

    for &region in EditorHitRegion::all_canonical() {
        let cursor = region.cursor();
        match region {
            EditorHitRegion::Text
            | EditorHitRegion::CodeText
            | EditorHitRegion::GutterOrMargin
            | EditorHitRegion::EmptyCanvas => assert_eq!(cursor, EditorCursor::IBeam),
            EditorHitRegion::Checkbox { .. }
            | EditorHitRegion::Link { .. }
            | EditorHitRegion::FootnoteRef { .. } => {
                assert_eq!(cursor, EditorCursor::PointingHand)
            }
            EditorHitRegion::HorizontalRule { .. }
            | EditorHitRegion::Scrollbar
            | EditorHitRegion::Popover
            | EditorHitRegion::Outside => assert_eq!(cursor, EditorCursor::Arrow),
            EditorHitRegion::WindowDragChrome => assert_eq!(cursor, EditorCursor::Move),
        }
    }

    let make_target = |region, b, off, word: (usize, usize), line_end: usize| PointerTarget {
        region,
        pos: Position::new(b, off),
        affinity: LineAffinity::Downstream,
        word_range: (Position::new(b, word.0), Position::new(b, word.1)),
        line_range: (Position::new(b, 0), Position::new(b, line_end)),
        doc_range: (Position::new(0, 0), Position::new(1, 20)),
    };

    let mut gm = PointerGestureMachine::new(500, 4, 4);
    let anchor = Position::new(0, 0);

    let down =
        |gm: &mut PointerGestureMachine, target, shift, ctrl, current_anchor, x, y, now_ms| {
            gm.pointer_down(PointerDownInput {
                target,
                shift,
                ctrl,
                current_anchor,
                x,
                y,
                now_ms,
            })
        };

    // Double-click selects word; drag forward then reverse past seed preserves entire seed word.
    let t_word = make_target(EditorHitRegion::Text, 0, 8, (6, 11), 20);
    down(&mut gm, t_word, false, false, anchor, 10, 10, 100);
    let eff2 = down(&mut gm, t_word, false, false, anchor, 11, 10, 200);
    assert_eq!(
        eff2.selection,
        Some((
            Position::new(0, 6),
            Position::new(0, 11),
            LineAffinity::Downstream
        ))
    );
    assert_eq!(
        gm.active_seed().unwrap().granularity,
        SelectGranularity::Word
    );

    let t_after = make_target(EditorHitRegion::Text, 0, 15, (12, 18), 20);
    let eff_fwd = gm.pointer_move(t_after, true, 0);
    assert_eq!(
        eff_fwd.selection,
        Some((
            Position::new(0, 6),
            Position::new(0, 18),
            LineAffinity::Downstream
        ))
    );
    let t_before = make_target(EditorHitRegion::Text, 0, 2, (0, 5), 20);
    let eff_back = gm.pointer_move(t_before, true, 0);
    assert_eq!(
        eff_back.selection,
        Some((
            Position::new(0, 11),
            Position::new(0, 0),
            LineAffinity::Downstream
        ))
    );
    let eff_inside = gm.pointer_move(t_word, true, 0);
    assert_eq!(
        eff_inside.selection,
        Some((
            Position::new(0, 6),
            Position::new(0, 11),
            LineAffinity::Downstream
        ))
    );
    gm.pointer_up(EditorHitRegion::Text);
    assert!(gm.is_idle());

    // Shift+click after double-click preserves word granularity from original seed.
    let eff_shift = down(&mut gm, t_after, true, false, anchor, 100, 10, 1000);
    assert_eq!(
        eff_shift.selection,
        Some((
            Position::new(0, 6),
            Position::new(0, 18),
            LineAffinity::Downstream
        ))
    );
    gm.pointer_up(EditorHitRegion::Text);

    // Triple-click selects whole block; 4th selects document; 5th wraps to single-click char.
    gm.cancel(CancelReason::Escape);
    down(&mut gm, t_word, false, false, anchor, 10, 10, 2000);
    down(&mut gm, t_word, false, false, anchor, 10, 10, 2100);
    let eff3 = down(&mut gm, t_word, false, false, anchor, 10, 10, 2200);
    assert_eq!(
        eff3.selection,
        Some((
            Position::new(0, 0),
            Position::new(0, 20),
            LineAffinity::Downstream
        ))
    );
    let eff4 = down(&mut gm, t_word, false, false, anchor, 10, 10, 2300);
    assert_eq!(
        eff4.selection,
        Some((
            Position::new(0, 0),
            Position::new(1, 20),
            LineAffinity::Downstream
        ))
    );
    let eff5 = down(&mut gm, t_word, false, false, anchor, 10, 10, 2400);
    assert_eq!(
        eff5.selection,
        Some((
            Position::new(0, 8),
            Position::new(0, 8),
            LineAffinity::Downstream
        ))
    );

    // Checkbox toggles only if released on the same checkbox; dragging off cancels.
    let t_cb0 = make_target(EditorHitRegion::Checkbox { block: 0 }, 0, 0, (0, 0), 0);
    assert_eq!(
        down(&mut gm, t_cb0, false, false, anchor, 5, 5, 3000).toggle_checkbox,
        None
    );
    assert_eq!(gm.pointer_up(EditorHitRegion::Text).toggle_checkbox, None);
    down(&mut gm, t_cb0, false, false, anchor, 5, 5, 3100);
    assert_eq!(
        gm.pointer_up(EditorHitRegion::Checkbox { block: 0 })
            .toggle_checkbox,
        Some(0)
    );

    // Rapid click on checkbox then text does not become double-click.
    let eff_after_cb = down(&mut gm, t_word, false, false, anchor, 5, 5, 3150);
    assert_eq!(
        eff_after_cb.selection,
        Some((
            Position::new(0, 8),
            Position::new(0, 8),
            LineAffinity::Downstream
        ))
    );
}

#[derive(Debug, Clone)]
enum PointerOp {
    Down {
        region_kind: u8,
        block: usize,
        off: usize,
        shift: bool,
        ctrl: bool,
        x: i32,
        y: i32,
        dt_ms: u64,
    },
    Move {
        region_kind: u8,
        block: usize,
        off: usize,
        left_pressed: bool,
        auto_scroll_dir: i8,
    },
    Up {
        region_kind: u8,
        block: usize,
    },
    StartWindowDrag,
    Cancel(u8),
}

fn pointer_op_strategy() -> impl Strategy<Value = PointerOp> {
    prop_oneof![
        4 => (0u8..8, 0usize..3, 0usize..24, any::<bool>(), any::<bool>(), 0i32..20, 0i32..20, 0u64..800)
            .prop_map(|(region_kind, block, off, shift, ctrl, x, y, dt_ms)| PointerOp::Down {
                region_kind,
                block,
                off,
                shift,
                ctrl,
                x,
                y,
                dt_ms,
            }),
        4 => (0u8..8, 0usize..3, 0usize..24, any::<bool>(), -1i8..=1)
            .prop_map(|(region_kind, block, off, left_pressed, auto_scroll_dir)| PointerOp::Move {
                region_kind,
                block,
                off,
                left_pressed,
                auto_scroll_dir,
            }),
        3 => (0u8..8, 0usize..3).prop_map(|(region_kind, block)| PointerOp::Up { region_kind, block }),
        1 => Just(PointerOp::StartWindowDrag),
        2 => (0u8..7).prop_map(PointerOp::Cancel),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]
    #[test]
    fn proptest_pointer_gesture_machine_invariants(ops in proptest::collection::vec(pointer_op_strategy(), 1..40)) {
        use scratchpad_core::{
            CancelReason, EditorHitRegion, PointerDownInput, PointerGestureMachine, PointerState,
            PointerTarget,
        };
        use scratchpad_core::model::{clamp_to_grapheme_boundary, word_range_at};

        let blocks = [
            "hello foo_bar 123.45",
            "café 👨‍👩‍👧‍👦 日本語 👍🏽...",
            "example.com   end",
        ];
        let mut gm = PointerGestureMachine::new(500, 4, 4);
        let mut doc = SlotDocument::from_markdown(&blocks.join("\n\n"));
        let mut now_ms = 0u64;

        let region_from = |k: u8, b: usize| match k {
            0 => EditorHitRegion::Text,
            1 => EditorHitRegion::CodeText,
            2 => EditorHitRegion::Checkbox { block: b },
            3 => EditorHitRegion::Link { block: b },
            4 => EditorHitRegion::FootnoteRef { block: b },
            5 => EditorHitRegion::HorizontalRule { block: b },
            6 => EditorHitRegion::GutterOrMargin,
            7 => EditorHitRegion::EmptyCanvas,
            _ => EditorHitRegion::Scrollbar,
        };
        let target_from = |k: u8, b: usize, raw_off: usize, doc: &SlotDocument| {
            let b_idx = b.min(doc.blocks().len() - 1);
            let txt = &doc.blocks()[b_idx].text;
            let off = clamp_to_grapheme_boundary(txt, raw_off.min(txt.len()));
            let pos = Position::new(b_idx, off);
            let (w_lo, w_hi) = word_range_at(txt, off);
            PointerTarget {
                region: region_from(k, b_idx),
                pos,
                affinity: LineAffinity::Downstream,
                word_range: (Position::new(b_idx, w_lo), Position::new(b_idx, w_hi)),
                line_range: doc.block_range(b_idx),
                doc_range: doc.doc_range(),
            }
        };

        for op in ops {
            let eff = match op {
                PointerOp::Down { region_kind, block, off, shift, ctrl, x, y, dt_ms } => {
                    now_ms = now_ms.saturating_add(dt_ms);
                    let target = target_from(region_kind, block, off, &doc);
                    gm.pointer_down(PointerDownInput {
                        target,
                        shift,
                        ctrl,
                        current_anchor: doc.selection().anchor,
                        x,
                        y,
                        now_ms,
                    })
                }
                PointerOp::Move { region_kind, block, off, left_pressed, auto_scroll_dir } => {
                    let target = target_from(region_kind, block, off, &doc);
                    let e = gm.pointer_move(target, left_pressed, auto_scroll_dir);
                    if !left_pressed {
                        prop_assert!(gm.is_idle(), "mouse move without left button must return Idle");
                    }
                    e
                }
                PointerOp::Up { region_kind, block } => {
                    let b_idx = block.min(doc.blocks().len() - 1);
                    let e = gm.pointer_up(region_from(region_kind, b_idx));
                    prop_assert!(gm.is_idle(), "pointer_up must always return Idle");
                    e
                }
                PointerOp::StartWindowDrag => {
                    gm.start_window_drag(0.5, 10.0);
                    prop_assert!(gm.is_window_dragging());
                    prop_assert!(!gm.is_selecting());
                    continue;
                }
                PointerOp::Cancel(code) => {
                    let reason = match code {
                        0 => CancelReason::Blur,
                        1 => CancelReason::Escape,
                        2 => CancelReason::CaptureLost,
                        3 => CancelReason::TabChange,
                        4 => CancelReason::DocMutated,
                        5 => CancelReason::KeyboardNav { extend: false },
                        _ => CancelReason::KeyboardNav { extend: true },
                    };
                    let e = gm.cancel(reason);
                    prop_assert!(gm.is_idle(), "cancel must always return Idle");
                    prop_assert_eq!(gm.auto_scroll_dir(), 0);
                    e
                }
            };

            if let Some((anchor, head, aff)) = eff.selection {
                doc.set_selection_range(anchor, head, aff);
                doc.assert_invariants();
                if let PointerState::Selecting(sess) = gm.state() {
                    let (lo, hi) = doc.selection().ordered();
                    prop_assert!(lo <= sess.seed.start && hi >= sess.seed.end,
                        "selection must always contain its anchor seed");
                }
            }
            prop_assert!(!(gm.is_selecting() && gm.is_window_dragging()));
        }
        gm.cancel(CancelReason::Blur);
        prop_assert!(gm.is_idle());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]
    #[test]
    fn proptest_word_boundary_helpers_on_unicode_strings(
        s in "[a-zA-Z0-9_\\.\\-\\s!@#\\(\\)\\u{00e9}\\u{0301}\\u{4e2d}\\u{6587}\\u{0e01}\\u{1f44d}\\u{1f3fd}\\u{200d}\\u{1f468}]{0,48}",
        raw_off in 0usize..64,
    ) {
        use scratchpad_core::model::{
            clamp_to_grapheme_boundary, next_word_boundary, prev_word_boundary, word_range_at,
        };
        let off = raw_off.min(s.len());
        let (lo, hi) = word_range_at(&s, off);
        prop_assert!(lo <= hi && hi <= s.len());
        prop_assert!(s.is_char_boundary(lo) && s.is_char_boundary(hi));
        prop_assert_eq!(clamp_to_grapheme_boundary(&s, lo), lo);
        prop_assert_eq!(clamp_to_grapheme_boundary(&s, hi), hi);
        if lo < hi {
            // Double-clicking inside the returned range is idempotent for the same class.
            let (lo2, hi2) = word_range_at(&s, lo);
            prop_assert!(s.is_char_boundary(lo2) && s.is_char_boundary(hi2));
        }

        let p = prev_word_boundary(&s, off);
        let n = next_word_boundary(&s, off);
        prop_assert!(p <= s.len() && n <= s.len());
        prop_assert!(s.is_char_boundary(p) && s.is_char_boundary(n));
        prop_assert_eq!(clamp_to_grapheme_boundary(&s, p), p);
        prop_assert_eq!(clamp_to_grapheme_boundary(&s, n), n);
    }
}

#[test]
fn core_regressions_indent_redo_turkish_casefold_and_unsafe_links() {
    let mut doc = SlotDocument::from_markdown("- item");
    for _ in 0..8 {
        doc.indent();
    }
    doc.insert_text("!");
    assert!(doc.undo());
    assert!(!doc.indent());
    assert!(doc.redo());
    assert!(doc.blocks()[0].text.contains('!'));

    let turkish = SlotDocument::from_markdown("İstanbul");
    let hits = turkish.find_matches("i\u{307}stanbul");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].block, 0);

    let unsafe_doc =
        SlotDocument::from_markdown("[bad](javascript:alert(1)) [ctrl](https://a.com/\n)");
    assert!(
        unsafe_doc.blocks()[0]
            .spans
            .iter()
            .all(|s| s.link.is_none())
    );
    assert!(!scratchpad_core::editor::is_safe_url("https://a.com/\0"));

    // Leading backslash + italic `*  *` must round-trip without shifting escapes.
    let mut esc = SlotDocument::new();
    esc.paste_plain_text(r"\*escaped\*");
    esc.move_up(false);
    esc.move_word_right(false);
    esc.insert_text("**bold**");
    assert!(esc.undo());
    assert!(esc.undo());
    esc.toggle_mark(InlineMarks::ITALIC);
    esc.indent();
    let md1 = esc.to_markdown();
    let md2 = to_markdown(&from_markdown(&md1));
    assert_eq!(md1, md2);

    // Leading `\~~~...` must not be stripped as an escaped tilde code fence.
    let mut fence = SlotDocument::new();
    fence.paste_plain_text("~~cut~~");
    fence.move_line_start(false);
    fence.insert_text("a");
    assert!(fence.undo());
    fence.move_word_right(false);
    fence.toggle_mark(InlineMarks::STRIKETHROUGH);
    fence.insert_text("https://rust-lang.org ");
    let fmd1 = fence.to_markdown();
    let fmd2 = to_markdown(&from_markdown(&fmd1));
    assert_eq!(fmd1, fmd2);

    // Depth-1 blockquote between same-kind callouts must round-trip without a duplicate header.
    let mut callout = SlotDocument::new();
    callout.paste_plain_text("> ");
    callout.insert_text("a");
    callout.replace_and_mark_global_utf16_range(None, "にほんご", None);
    callout.insert_text("a");
    callout.paste_plain_text("> [!NOTE] ");
    callout.insert_soft_break();
    callout.move_word_left(false);
    callout.move_line_up();
    let cmd1 = callout.to_markdown();
    let cmd2 = to_markdown(&from_markdown(&cmd1));
    assert_eq!(cmd1, cmd2);

    // Bullet list whose body starts with spaces + `---` must escape `-`, not the leading space.
    let mut bullet_hr = SlotDocument::new();
    bullet_hr.indent();
    bullet_hr.insert_text("---");
    bullet_hr.toggle_block_kind(BlockKind::BulletList { indent: 0 });
    let bmd1 = bullet_hr.to_markdown();
    let bmd2 = to_markdown(&from_markdown(&bmd1));
    assert_eq!(bmd1, bmd2);

    // Invalid LinkRefDef fallback with a single `$` must match Paragraph dollar escaping.
    let mut linkref = SlotDocument::new();
    linkref.paste_plain_text("[r]: https://example.com\n[go][r]");
    linkref.move_up(false);
    linkref.paste_plain_text("$x^2$");
    linkref.backspace();
    let lmd1 = linkref.to_markdown();
    let lmd2 = to_markdown(&from_markdown(&lmd1));
    assert_eq!(lmd1, lmd2);

    // Invalid LinkRefDef fallback followed by HorizontalRule must emit `***` (not Setext `---`).
    let mut linkref_hr = SlotDocument::new();
    linkref_hr.paste_plain_text("[r]: https://example.com\n---");
    linkref_hr.move_up(false);
    linkref_hr.insert_text(" go");
    let hmd1 = linkref_hr.to_markdown();
    let hmd2 = to_markdown(&from_markdown(&hmd1));
    assert_eq!(hmd1, hmd2);

    // Fallback HtmlBlock followed by HorizontalRule must emit `***` (not Setext `---`).
    let mut html_hr = SlotDocument::new();
    html_hr.paste_plain_text("<div>hi</div>\n---");
    html_hr.move_up(false);
    html_hr.move_line_start(false);
    html_hr.delete();
    let xmd1 = html_hr.to_markdown();
    let xmd2 = to_markdown(&from_markdown(&xmd1));
    assert_eq!(xmd1, xmd2);

    // Invalid LinkRefDef fallback with `|` after a GFM table must escape `|`.
    let mut table_linkref = SlotDocument::new();
    table_linkref.paste_plain_text("| a | b |\n| --- | --- |\n[r]: https://example.com");
    table_linkref.insert_text(" | tail");
    let tmd1 = table_linkref.to_markdown();
    let tmd2 = to_markdown(&from_markdown(&tmd1));
    assert_eq!(tmd1, tmd2);
}
