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
fn code_fences_enforce_0_to_3_leading_spaces() {
    assert_eq!(
        parse_code_fence("```rust"),
        Some(('`', 3, Some("rust".to_owned())))
    );
    assert_eq!(
        parse_code_fence("   ```rust"),
        Some(('`', 3, Some("rust".to_owned())))
    );
    assert_eq!(parse_code_fence("    ```rust"), None);
    assert_eq!(parse_code_fence("\t```rust"), None);

    assert!(is_closing_code_fence("```", '`', 3));
    assert!(is_closing_code_fence("   ```  \t", '`', 3));
    assert!(!is_closing_code_fence("    ```", '`', 3));
    assert!(!is_closing_code_fence("\t```", '`', 3));

    // Leading-space code fence in paragraph escapes and round-trips losslessly.
    let prefixed = vec![
        Block::paragraph("```rust"),
        Block::paragraph("  ```rust"),
        Block::paragraph("   ~~~py"),
    ];
    let serialized = to_markdown(&prefixed);
    assert_eq!(from_markdown(&serialized), prefixed);
}

#[test]
fn autolinks_and_url_validation_hardening() {
    use scratchpad_core::editor::is_safe_url;

    // Tightened URL validation: reject leading/trailing/internal whitespace and bare schemes.
    for bad in [
        " https://a.com",
        "https://a.com ",
        "https://a.com/x y",
        "https://a.com/\tfoo",
        "https://",
        "http://",
        "mailto:",
        "https://a.com/\0",
        "javascript:alert(1)",
        "file:///etc/passwd",
    ] {
        assert!(!is_safe_url(bad), "expected reject for {bad:?}");
    }
    for good in [
        "http://a",
        "https://example.org/a(b)",
        "mailto:user@example.com",
    ] {
        assert!(is_safe_url(good), "expected accept for {good:?}");
    }

    // parse_link_at rejects untrimmed spaces in URL destination.
    let untrimmed = from_markdown("[click]( https://example.com )");
    assert_eq!(untrimmed[0].link_at(0), None);

    // Explicit angle-bracket autolinks parse in from_markdown and round-trip losslessly.
    let angle = from_markdown("<https://example.com> <http://a> <mailto:a@b.c> <user@example.com>");
    assert_eq!(angle[0].link_at(0), Some("https://example.com"));
    assert_eq!(angle[0].link_at(20), Some("http://a"));
    assert_eq!(angle[0].link_at(29), Some("mailto:a@b.c"));
    assert_eq!(angle[0].link_at(42), Some("mailto:user@example.com"));
    assert_eq!(
        angle[0].text,
        "https://example.com http://a mailto:a@b.c user@example.com"
    );

    // Literal "<https://example.com>" escapes '<' and round-trips as plain text.
    let lit = vec![Block::paragraph("<https://example.com>")];
    let md = to_markdown(&lit);
    assert_eq!(from_markdown(&md), lit);

    // Unlinked bare URL stays unlinked across from_markdown/to_markdown (preserves md1 == md2).
    let bare = from_markdown("https://example.com");
    assert_eq!(bare[0].link_at(0), None);
    assert_eq!(to_markdown(&bare), "https://example.com");

    // Live typing autolinks "http://a", preserves balanced parens, strips unmatched trailing punct.
    let mut short = SlotDocument::new();
    short.insert_text("http://a");
    short.insert_text(" ");
    assert_eq!(short.blocks()[0].link_at(0), Some("http://a"));

    let mut parens = SlotDocument::new();
    parens.insert_text("https://example.org/a(b).)");
    parens.insert_text(" ");
    assert_eq!(
        parens.blocks()[0].link_at(0),
        Some("https://example.org/a(b)")
    );
    assert_eq!(parens.blocks()[0].text, "https://example.org/a(b).) ");

    // Live autolink must NOT strip InlineMarks::CODE (neither on Space nor Enter).
    let mut code_space = SlotDocument::new();
    code_space.toggle_mark(InlineMarks::CODE);
    code_space.insert_text("https://example.com");
    code_space.insert_text(" ");
    assert_eq!(code_space.blocks()[0].link_at(0), None);
    assert!(
        code_space.blocks()[0].spans[0]
            .marks
            .contains(InlineMarks::CODE)
    );

    let mut code_enter = SlotDocument::new();
    code_enter.toggle_mark(InlineMarks::CODE);
    code_enter.insert_text("https://example.com");
    code_enter.insert_newline();
    assert_eq!(code_enter.blocks()[0].link_at(0), None);
    assert!(
        code_enter.blocks()[0].spans[0]
            .marks
            .contains(InlineMarks::CODE)
    );

    // Code span inside a token must block autolink even when not starting at word_start.
    let mut mid_code = SlotDocument::new();
    mid_code.insert_text("https://");
    mid_code.toggle_mark(InlineMarks::CODE);
    mid_code.insert_text("example.com");
    mid_code.toggle_mark(InlineMarks::CODE);
    mid_code.insert_text(" ");
    assert_eq!(mid_code.blocks()[0].link_at(0), None);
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
