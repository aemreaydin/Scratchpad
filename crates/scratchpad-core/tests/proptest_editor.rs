use proptest::prelude::*;
use scratchpad_core::{BlockKind, InlineMarks, SlotDocument, from_markdown, to_markdown};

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
