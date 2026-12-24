//! Characterization tests pinning current extended-Markdown behavior on `v0.7.0`
//! before implementing `SPEC-extended-markdown.md` slices one by one.

use scratchpad_core::{
    Block, BlockKind, InlineMarks, SlotDocument, from_markdown,
    markdown::{is_closing_code_fence, parse_code_fence},
    to_markdown,
};

#[test]
fn checklists_keystroke_and_single_call_triggers() {
    // Keystroke-by-keystroke "- [ ] ", "* [ ] ", "+ [ ] ", "- [x] ", "- [X] ", "- [] ".
    let keystroke_cases = [
        (["-", " ", "[", " ", "]", " "], false),
        (["*", " ", "[", " ", "]", " "], false),
        (["+", " ", "[", " ", "]", " "], false),
        (["-", " ", "[", "x", "]", " "], true),
        (["-", " ", "[", "X", "]", " "], true),
    ];
    for (keys, expected_checked) in keystroke_cases {
        let mut typed = SlotDocument::new();
        for ch in keys {
            typed.insert_text(ch);
        }
        assert_eq!(
            typed.blocks()[0].kind,
            BlockKind::Checklist {
                indent: 0,
                checked: expected_checked
            },
            "keys={keys:?}"
        );
        assert_eq!(typed.blocks()[0].text, "", "keys={keys:?}");
    }

    // Keystroke "- [] " promotes BulletList to unchecked Checklist.
    let mut empty_brackets = SlotDocument::new();
    for ch in ["-", " ", "[", "]", " "] {
        empty_brackets.insert_text(ch);
    }
    assert_eq!(
        empty_brackets.blocks()[0].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: false
        }
    );
    assert_eq!(empty_brackets.blocks()[0].text, "");

    // Indented bullet list (indent = 2) preserves indent on promotion and 1-step Undo reverts cleanly.
    for (prefix, expected_checked) in [
        ("[ ] ", false),
        ("[] ", false),
        ("[x] ", true),
        ("[X] ", true),
    ] {
        let mut doc = SlotDocument::from_markdown("    - ");
        assert_eq!(doc.blocks()[0].kind, BlockKind::BulletList { indent: 2 });
        doc.set_cursor(scratchpad_core::Position::new(0, 0), false);
        for ch in prefix.chars() {
            doc.insert_text(&ch.to_string());
        }
        assert_eq!(
            doc.blocks()[0].kind,
            BlockKind::Checklist {
                indent: 2,
                checked: expected_checked
            },
            "prefix={prefix:?}"
        );
        assert_eq!(doc.blocks()[0].text, "");
        assert!(doc.undo());
        assert_eq!(doc.blocks()[0].kind, BlockKind::BulletList { indent: 2 });
        assert_eq!(doc.blocks()[0].text, prefix);
    }

    // Single-call Paragraph triggers for direct and marker-prefixed checklists.
    for (input, expected_checked) in [
        ("[ ] ", false),
        ("[x] ", true),
        ("[X] ", true),
        ("[] ", false),
        ("- [ ] ", false),
        ("- [x] ", true),
        ("- [X] ", true),
        ("* [ ] ", false),
        ("* [x] ", true),
        ("* [X] ", true),
        ("+ [ ] ", false),
        ("+ [x] ", true),
        ("+ [X] ", true),
    ] {
        let mut doc = SlotDocument::new();
        let outcome = doc.insert_text(input);
        assert!(outcome.trigger_fired, "input={input:?}");
        assert_eq!(
            doc.blocks()[0].kind,
            BlockKind::Checklist {
                indent: 0,
                checked: expected_checked
            },
            "input={input:?}"
        );
        assert_eq!(doc.blocks()[0].text, "");
    }
}

#[test]
fn checklists_parse_and_roundtrip_markers_and_bare_eol() {
    let parsed = from_markdown("- [ ] task\n- [x] done\n- [X] done2\n* [ ] star\n+ [x] plus");
    assert_eq!(
        parsed[0].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: false
        }
    );
    assert_eq!(
        parsed[1].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: true
        }
    );
    assert_eq!(
        parsed[2].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: true
        }
    );
    assert_eq!(
        parsed[3].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: false
        }
    );
    assert_eq!(parsed[3].text, "star");
    assert_eq!(
        parsed[4].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: true
        }
    );
    assert_eq!(parsed[4].text, "plus");
    assert_eq!(
        to_markdown(&parsed),
        "- [ ] task\n- [x] done\n- [x] done2\n- [ ] star\n- [x] plus"
    );

    // Exact-EOL bare markers parse as empty Checklist items.
    for (line, expected_checked) in [
        ("- [ ]", false),
        ("- [x]", true),
        ("- [X]", true),
        ("* [ ]", false),
        ("* [X]", true),
        ("+ [ ]", false),
        ("+ [x]", true),
    ] {
        let b = from_markdown(line);
        assert_eq!(
            b[0].kind,
            BlockKind::Checklist {
                indent: 0,
                checked: expected_checked
            },
            "line={line:?}"
        );
        assert_eq!(b[0].text, "");
    }

    // No space and not EOL: "- [ ]foo" stays a BulletList with literal "[ ]foo".
    let not_task = from_markdown("- [ ]foo");
    assert_eq!(not_task[0].kind, BlockKind::BulletList { indent: 0 });
    assert_eq!(not_task[0].text, "[ ]foo");

    // Literal paragraphs with "+ " and "+ [ ] " round-trip losslessly.
    let lit = vec![Block::paragraph("+ foo"), Block::paragraph("+ [ ] bar")];
    let md = to_markdown(&lit);
    assert_eq!(from_markdown(&md), lit);
}

#[test]
fn char_code_fences_current_behavior() {
    assert_eq!(
        parse_code_fence("```rust"),
        Some(('`', 3, Some("rust".to_owned())))
    );
    // Current parse_code_fence requires column 0.
    assert_eq!(parse_code_fence("  ```rust"), None);
    // Current is_closing_code_fence uses line.trim(), accepting 4+ leading spaces.
    assert!(is_closing_code_fence("    ```", '`', 3));

    let md = "```rust\nfn main() {}\n```";
    let blocks = from_markdown(md);
    assert_eq!(
        blocks[0].kind,
        BlockKind::CodeBlock {
            language: Some("rust".to_owned())
        }
    );
    assert_eq!(to_markdown(&blocks), md);

    let prefixed = vec![Block::paragraph("```rust")];
    let serialized = to_markdown(&prefixed);
    assert_eq!(from_markdown(&serialized), prefixed);
}

#[test]
fn char_links_and_autolinks_current_behavior() {
    let md = "[label](https://example.com)";
    let blocks = from_markdown(md);
    assert_eq!(blocks[0].text, "label");
    assert_eq!(blocks[0].link_at(0), Some("https://example.com"));
    assert_eq!(to_markdown(&blocks), md);

    // Disallowed schemes are already rejected at parse time by parse_link_at.
    let bad_js = from_markdown("[x](javascript:alert(1))");
    assert_eq!(bad_js[0].link_at(0), None);
    let bad_file = from_markdown("[x](file:///etc/passwd)");
    assert_eq!(bad_file[0].link_at(0), None);

    // Bare URL stays plain paragraph in from_markdown.
    let bare = from_markdown("https://example.com");
    assert_eq!(bare[0].link_at(0), None);
    assert_eq!(bare[0].text, "https://example.com");

    // Angle-bracket autolink currently stays plain paragraph.
    let angle = from_markdown("<https://example.com>");
    assert_eq!(angle[0].link_at(1), None);
    assert_eq!(angle[0].text, "<https://example.com>");

    // Live typing autolinks on Space.
    let mut on_space = SlotDocument::new();
    on_space.insert_text("https://example.com");
    on_space.insert_text(" ");
    assert_eq!(on_space.blocks()[0].link_at(0), Some("https://example.com"));

    // Live typing autolinks on Enter.
    let mut on_enter = SlotDocument::new();
    on_enter.insert_text("https://example.com");
    on_enter.insert_newline();
    assert_eq!(on_enter.blocks()[0].link_at(0), Some("https://example.com"));
}

#[test]
fn char_inline_marks_and_unimplemented_syntax() {
    let md = "**bold** *italic* ~~strike~~ `code`";
    let blocks = from_markdown(md);
    assert_eq!(to_markdown(&blocks), md);
    assert!(blocks[0].spans[0].marks.contains(InlineMarks::BOLD));

    // Live trigger + 1-step Undo reverts back to literal trigger text.
    let mut doc = SlotDocument::new();
    doc.insert_text("**hi**");
    assert_eq!(doc.blocks()[0].text, "hi");
    assert!(doc.undo());
    assert_eq!(doc.blocks()[0].text, "**hi**");

    // Extended syntax items not yet implemented parse as plain paragraphs.
    for sample in [
        "==highlight==",
        "H~2~O",
        "X^2^",
        "term\n: def",
        "[^1]\n[^1]: note",
    ] {
        let b = from_markdown(sample);
        assert!(b.iter().all(|blk| blk.kind == BlockKind::Paragraph));
        assert!(b.iter().all(|blk| blk.spans.is_empty()));
    }
}

#[test]
fn char_paste_current_behavior() {
    // paste_plain_text currently skips triggers and inserts literal Markdown.
    let mut doc = SlotDocument::new();
    doc.paste_plain_text("- [ ] item\n**bold**");
    assert_eq!(doc.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[0].text, "- [ ] item");
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[1].text, "**bold**");

    // URL paste over non-empty selection wraps as link.
    let mut wrapped = SlotDocument::new();
    wrapped.insert_text("click here");
    wrapped.select_all();
    wrapped.paste_plain_text("https://example.com");
    assert_eq!(wrapped.blocks()[0].link_at(0), Some("https://example.com"));
    assert_eq!(wrapped.to_markdown(), "[click here](https://example.com)");

    // paste_raw_text inserts without running triggers.
    let mut raw = SlotDocument::new();
    raw.paste_raw_text("**bold**");
    assert_eq!(raw.blocks()[0].text, "**bold**");
    assert!(raw.blocks()[0].spans.is_empty());
}
