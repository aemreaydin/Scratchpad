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
}

#[test]
fn inline_marks_highlight_subscript_superscript_roundtrip_and_escaping() {
    use scratchpad_core::InlineSpan;

    // Basic parse + serialize round-trip.
    let md = "==highlight== H~2~O X^2^";
    let blocks = from_markdown(md);
    assert_eq!(blocks[0].text, "highlight H2O X2");
    assert_eq!(blocks[0].spans[0].marks, InlineMarks::HIGHLIGHT);
    assert_eq!(blocks[0].spans[1].marks, InlineMarks::SUBSCRIPT);
    assert_eq!(blocks[0].spans[2].marks, InlineMarks::SUPERSCRIPT);
    assert_eq!(to_markdown(&blocks), md);

    // STRIKETHROUGH | SUBSCRIPT ("~~~x~~~") round-trips cleanly.
    let mut combo = Block::paragraph("x");
    combo.spans = vec![InlineSpan::new(
        0..1,
        InlineMarks::STRIKETHROUGH.union(InlineMarks::SUBSCRIPT),
        None,
    )];
    let combo_md = to_markdown(&[combo.clone()]);
    assert_eq!(from_markdown(&combo_md), vec![combo]);

    // Existing tilde-fence paragraph still round-trips.
    let tilde_fence = vec![Block::paragraph("~~~cpp")];
    assert_eq!(from_markdown(&to_markdown(&tilde_fence)), tilde_fence);

    // Interior/boundary `=` escaping cases.
    let cases = [
        {
            let mut b = Block::paragraph("foobar");
            b.spans = vec![InlineSpan::new(0..4, InlineMarks::HIGHLIGHT, None)];
            b
        },
        {
            let mut b = Block::paragraph("foo=bar");
            b.spans = vec![InlineSpan::new(0..4, InlineMarks::HIGHLIGHT, None)];
            b
        },
        {
            let mut b = Block::paragraph("=");
            b.spans = vec![InlineSpan::new(0..1, InlineMarks::HIGHLIGHT, None)];
            b
        },
        {
            let mut b = Block::paragraph("a=foo");
            b.spans = vec![InlineSpan::new(2..5, InlineMarks::HIGHLIGHT, None)];
            b
        },
        {
            let mut b = Block::paragraph("a=b");
            b.spans = vec![
                InlineSpan::new(0..2, InlineMarks::BOLD.union(InlineMarks::HIGHLIGHT), None),
                InlineSpan::new(2..3, InlineMarks::HIGHLIGHT, None),
            ];
            b
        },
    ];
    for c in cases {
        let ser = to_markdown(std::slice::from_ref(&c));
        assert_eq!(from_markdown(&ser), vec![c], "ser={ser:?}");
    }

    // Plain "a = b" stays unescaped on disk.
    let plain_eq = vec![Block::paragraph("a = b")];
    assert_eq!(to_markdown(&plain_eq), "a = b");

    // \= and \^ unescape cleanly.
    let escaped = from_markdown(r"a \= b \^ c");
    assert_eq!(escaped[0].text, "a = b ^ c");
    assert!(escaped[0].spans.is_empty());

    // SUBSCRIPT/SUPERSCRIPT mutual exclusivity in parse_inline_segment, normalize_spans, toggle_mark.
    let nested_sub = from_markdown("~H^2^O~");
    assert!(nested_sub[0].spans.iter().all(|s| {
        !(s.marks.contains(InlineMarks::SUBSCRIPT) && s.marks.contains(InlineMarks::SUPERSCRIPT))
    }));
    let nested_sup = from_markdown("^x~1~^");
    assert!(nested_sup[0].spans.iter().all(|s| {
        !(s.marks.contains(InlineMarks::SUBSCRIPT) && s.marks.contains(InlineMarks::SUPERSCRIPT))
    }));

    let mut both = Block::paragraph("x");
    both.spans = vec![InlineSpan::new(
        0..1,
        InlineMarks::SUBSCRIPT.union(InlineMarks::SUPERSCRIPT),
        None,
    )];
    both.normalize_spans();
    assert_eq!(both.spans[0].marks, InlineMarks::SUBSCRIPT);

    let mut doc_excl = SlotDocument::from_markdown("abc");
    doc_excl.select_all();
    doc_excl.toggle_mark(InlineMarks::SUBSCRIPT);
    assert_eq!(doc_excl.blocks()[0].spans[0].marks, InlineMarks::SUBSCRIPT);
    doc_excl.toggle_mark(InlineMarks::SUPERSCRIPT);
    assert_eq!(
        doc_excl.blocks()[0].spans[0].marks,
        InlineMarks::SUPERSCRIPT
    );
    doc_excl.assert_invariants();
}

#[test]
fn inline_marks_live_triggers_and_guards() {
    // ==hi==, H~2~O, X^2^ with 1-step Undo.
    for (input, expected_text, expected_mark) in [
        ("==hi==", "hi", InlineMarks::HIGHLIGHT),
        ("H~2~O", "H2O", InlineMarks::SUBSCRIPT),
        ("X^2^", "X2", InlineMarks::SUPERSCRIPT),
    ] {
        let mut doc = SlotDocument::new();
        for ch in input.chars() {
            doc.insert_text(&ch.to_string());
        }
        assert_eq!(doc.blocks()[0].text, expected_text, "input={input:?}");
        assert!(
            doc.blocks()[0]
                .spans
                .iter()
                .any(|s| s.marks.contains(expected_mark)),
            "input={input:?}"
        );
        assert!(doc.undo());
        assert_ne!(doc.blocks()[0].text, expected_text);
    }

    // Typing ~~strike~~ keystroke-by-keystroke must NOT hijack at ~~strike~ into subscript.
    let mut strike = SlotDocument::new();
    for ch in "~~strike~~".chars() {
        strike.insert_text(&ch.to_string());
    }
    assert_eq!(strike.blocks()[0].text, "strike");
    assert_eq!(
        strike.blocks()[0].spans[0].marks,
        InlineMarks::STRIKETHROUGH
    );

    // Inline CODE mode suppresses ==, ~, ^ live triggers.
    let mut in_code = SlotDocument::new();
    in_code.toggle_mark(InlineMarks::CODE);
    for ch in "a == b == c ~x~ y^2^".chars() {
        in_code.insert_text(&ch.to_string());
    }
    assert_eq!(in_code.blocks()[0].text, "a == b == c ~x~ y^2^");
    assert_eq!(in_code.blocks()[0].spans[0].marks, InlineMarks::CODE);

    // URL-contains guard skips triggers inside parenthesized or angle-bracketed URLs.
    let mut url_paren = SlotDocument::new();
    for ch in "(https://example.com/~alice/~bob)".chars() {
        url_paren.insert_text(&ch.to_string());
    }
    assert_eq!(
        url_paren.blocks()[0].text,
        "(https://example.com/~alice/~bob)"
    );
    assert!(url_paren.blocks()[0].spans.is_empty());
}

#[test]
fn inline_marks_dos_bounds_normalize_and_delimiters() {
    use scratchpad_core::InlineSpan;
    use std::time::Instant;

    let start = Instant::now();
    let stars = "*".repeat(200_000);
    let _ = from_markdown(&stars);
    let tildes = "~".repeat(200_000);
    let _ = from_markdown(&tildes);

    // 50,000 disjoint spans through normalize_spans().
    let mut big = Block::paragraph("a".repeat(100_000));
    big.spans = (0..50_000)
        .map(|i| InlineSpan::new((i * 2)..(i * 2 + 1), InlineMarks::BOLD, None))
        .collect();
    big.normalize_spans();
    assert_eq!(big.spans.len(), 50_000);
    assert!(
        start.elapsed().as_secs_f32() < 3.0,
        "normalization/delimiter scan too slow: {:?}",
        start.elapsed()
    );
}

#[test]
fn char_paste_current_behavior() {
    // paste_plain_text parses Markdown outside code contexts (see Slice 7 tests).
    let mut doc = SlotDocument::new();
    doc.paste_plain_text("- [ ] item\n**bold**");
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: false
        }
    );
    assert_eq!(doc.blocks()[0].text, "item");
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[1].text, "bold");
    assert!(doc.blocks()[1].spans[0].marks.contains(InlineMarks::BOLD));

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

#[test]
fn definition_lists_parse_roundtrip_triggers_and_lifecycle() {
    // Multi-definition parsing & round-trip.
    let md = "Term\n: def 1\n: def 2";
    let blocks = from_markdown(md);
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(blocks[0].text, "Term");
    assert_eq!(blocks[1].kind, BlockKind::DefinitionDesc);
    assert_eq!(blocks[1].text, "def 1");
    assert_eq!(blocks[2].kind, BlockKind::DefinitionDesc);
    assert_eq!(blocks[2].text, "def 2");
    assert_eq!(to_markdown(&blocks), md);
    assert_eq!(
        scratchpad_core::to_plain_text(&blocks),
        "Term\ndef 1\ndef 2"
    );

    // Orphan DefinitionDesc at block 0 round-trips cleanly.
    let orphan = from_markdown(": orphan");
    assert_eq!(orphan.len(), 1);
    assert_eq!(orphan[0].kind, BlockKind::DefinitionDesc);
    assert_eq!(orphan[0].text, "orphan");
    assert_eq!(to_markdown(&orphan), ": orphan");

    // Raw line \: not a def stays Paragraph(": not a def") and round-trips.
    let esc = from_markdown(r"\: not a def");
    assert_eq!(esc.len(), 1);
    assert_eq!(esc[0].kind, BlockKind::Paragraph);
    assert_eq!(esc[0].text, ": not a def");
    assert_eq!(to_markdown(&esc), r"\: not a def");

    // Live `: ` trigger does NOT fire at block 0 or after empty Paragraph.
    let mut at_zero = SlotDocument::new();
    at_zero.insert_text(":");
    at_zero.insert_text(" ");
    assert_eq!(at_zero.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(at_zero.blocks()[0].text, ": ");

    let mut after_empty = SlotDocument::new();
    after_empty.insert_newline();
    after_empty.insert_text(":");
    after_empty.insert_text(" ");
    assert_eq!(after_empty.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(after_empty.blocks()[1].text, ": ");

    // Live `: ` trigger fires after non-empty Paragraph, Undo reverts in 1 step.
    let mut doc = SlotDocument::new();
    doc.insert_text("Term");
    doc.insert_newline();
    doc.insert_text(":");
    doc.insert_text(" ");
    assert_eq!(doc.blocks()[1].kind, BlockKind::DefinitionDesc);
    assert_eq!(doc.blocks()[1].text, "");
    assert!(doc.undo());
    assert_eq!(doc.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(doc.blocks()[1].text, ": ");

    // Redo/re-trigger and continue multi-definition on Enter.
    assert!(doc.redo());
    assert_eq!(doc.blocks()[1].kind, BlockKind::DefinitionDesc);
    doc.insert_text("first");
    doc.insert_newline();
    assert_eq!(doc.blocks()[2].kind, BlockKind::DefinitionDesc);
    // Enter on empty DefinitionDesc exits to Paragraph.
    doc.insert_newline();
    assert_eq!(doc.blocks()[2].kind, BlockKind::Paragraph);

    // Backspace at col 0 demotes DefinitionDesc to Paragraph.
    let mut bs = SlotDocument::from_markdown("Term\n: def");
    bs.set_cursor(scratchpad_core::Position::new(1, 0), false);
    bs.backspace();
    assert_eq!(bs.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(bs.blocks()[1].text, "def");
}

#[test]
fn footnotes_parse_roundtrip_id_validation_and_escaping() {
    // Basic inline ref + single-paragraph def + exact-EOL empty def.
    let md = "See note[^1].\n[^1]: Footnote body\n[^empty]:";
    let blocks = from_markdown(md);
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].text, "See note[1].");
    assert_eq!(blocks[0].footnote_refs.len(), 1);
    assert_eq!(blocks[0].footnote_refs[0].id, "1");
    assert_eq!(
        &blocks[0].text[blocks[0].footnote_refs[0].range.clone()],
        "[1]"
    );
    assert!(blocks[0].spans.is_empty());
    assert_eq!(
        blocks[1].kind,
        BlockKind::FootnoteDef { id: "1".to_owned() }
    );
    assert_eq!(blocks[1].text, "Footnote body");
    assert_eq!(
        blocks[2].kind,
        BlockKind::FootnoteDef {
            id: "empty".to_owned()
        }
    );
    assert_eq!(blocks[2].text, "");
    assert_eq!(to_markdown(&blocks), md);
    assert_eq!(
        scratchpad_core::to_plain_text(&blocks),
        "See note[1].\n[1]: Footnote body\n[empty]: "
    );

    // ID validation: non-empty <= 64 ASCII [A-Za-z0-9_-].
    let max_ok = format!("a[^{}]b", "a".repeat(64));
    let ok_blocks = from_markdown(&max_ok);
    assert_eq!(ok_blocks[0].footnote_refs.len(), 1);
    let too_long = format!("a[^{}]b", "a".repeat(65));
    let bad_blocks = from_markdown(&too_long);
    assert!(bad_blocks[0].footnote_refs.is_empty());
    for invalid in ["[^]", "[^bad id]", "[^a.b]", "[^café]"] {
        let b = from_markdown(invalid);
        assert!(b[0].footnote_refs.is_empty(), "should reject {invalid:?}");
    }

    // Literal Paragraph("[^1]: body") round-trips without double-escaping.
    let lit = vec![Block::paragraph("[^1]: body")];
    let ser = to_markdown(&lit);
    assert_eq!(ser, r"\[\^1\]: body");
    assert_eq!(from_markdown(&ser), lit);
    let ext = from_markdown(r"\[^1]: body");
    assert_eq!(ext[0].kind, BlockKind::Paragraph);
    assert_eq!(ext[0].text, "[^1]: body");

    // Mutual exclusivity with Link and CODE.
    let esc_link_label = from_markdown(r"[foo \[\^1\] bar](https://example.com)");
    assert!(esc_link_label[0].footnote_refs.is_empty());
    assert_eq!(esc_link_label[0].link_at(0), Some("https://example.com"));
    let mut apply_doc = SlotDocument::from_markdown("a [^1] b");
    apply_doc.select_all();
    apply_doc.apply_link("https://example.com");
    assert_eq!(
        apply_doc.to_markdown(),
        "[a ](https://example.com)[^1][ b](https://example.com)"
    );
    assert_eq!(
        to_markdown(&from_markdown(&apply_doc.to_markdown())),
        apply_doc.to_markdown()
    );
    let code_with_fn = from_markdown("`[^1]`");
    assert!(code_with_fn[0].footnote_refs.is_empty());
    assert_eq!(code_with_fn[0].spans[0].marks, InlineMarks::CODE);
}

#[test]
fn footnotes_atomicity_exclusivity_triggers_and_pointer() {
    use scratchpad_core::{
        EditorHitRegion, LineAffinity, PointerDownInput, PointerGestureMachine, PointerTarget,
        Position, Selection,
    };

    // clear_inline_formatting and normalize_spans never touch footnote_refs.
    let mut doc = SlotDocument::from_markdown("a [^1] b\n[^1]: note");
    doc.assert_invariants();
    doc.select_all();
    doc.clear_inline_formatting();
    assert_eq!(doc.blocks()[0].footnote_refs.len(), 1);
    doc.blocks()[0].clone().normalize_spans();
    assert_eq!(doc.blocks()[0].footnote_refs.len(), 1);

    // Selected markdown emits [^id].
    doc.set_selection_range(
        Position::new(0, 0),
        Position::new(0, doc.blocks()[0].text.len()),
        LineAffinity::Downstream,
    );
    assert_eq!(doc.selected_markdown().as_deref(), Some("a [^1] b"));

    // find_matches searches visible "[id]" without splitting refs.
    let matches = doc.find_matches("[1]");
    assert_eq!(matches.len(), 1);
    assert_eq!(doc.blocks()[0].footnote_refs.len(), 1);

    // Applying Link or CODE excludes footnote_refs range.
    doc.apply_link("https://example.com");
    doc.assert_invariants();
    // "a [1] b": offset 3 is strictly inside the atomic ref [1] (2..5).
    assert_eq!(doc.blocks()[0].link_at(3), None);
    assert_eq!(doc.blocks()[0].footnote_refs.len(), 1);
    doc.toggle_mark(InlineMarks::CODE);
    doc.assert_invariants();
    assert_eq!(doc.blocks()[0].footnote_refs.len(), 1);

    // Backspace at end of ref deletes the entire atomic ref cleanly.
    let mut bs = SlotDocument::from_markdown("x[^1]y");
    let ref_end = bs.blocks()[0].footnote_refs[0].range.end;
    bs.set_cursor(Position::new(0, ref_end), false);
    bs.backspace();
    assert_eq!(bs.blocks()[0].text, "xy");
    assert!(bs.blocks()[0].footnote_refs.is_empty());
    bs.assert_invariants();

    // Delete at start of ref deletes the entire atomic ref cleanly.
    let mut del = SlotDocument::from_markdown("x[^1]y");
    let ref_start = del.blocks()[0].footnote_refs[0].range.start;
    del.set_cursor(Position::new(0, ref_start), false);
    del.delete();
    assert_eq!(del.blocks()[0].text, "xy");
    assert!(del.blocks()[0].footnote_refs.is_empty());
    del.assert_invariants();

    // Live [^note]: trigger + 1-step Undo + continuation -> Paragraph.
    let mut trig = SlotDocument::new();
    for ch in "[^note]: ".chars() {
        trig.insert_text(&ch.to_string());
    }
    assert_eq!(
        trig.blocks()[0].kind,
        BlockKind::FootnoteDef {
            id: "note".to_owned()
        }
    );
    assert!(trig.undo());
    assert_eq!(trig.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(trig.blocks()[0].text, "[^note]: ");
    assert!(trig.redo());
    trig.insert_text("body");
    trig.insert_newline();
    assert_eq!(trig.blocks()[1].kind, BlockKind::Paragraph);

    // PointerEffects::open_footnote on Cmd/Ctrl+Click.
    let mut gm = PointerGestureMachine::default();
    let target = PointerTarget {
        region: EditorHitRegion::FootnoteRef { block: 0 },
        pos: Position::new(0, 2),
        affinity: LineAffinity::Downstream,
        word_range: (Position::new(0, 0), Position::new(0, 3)),
        line_range: (Position::new(0, 0), Position::new(0, 3)),
        doc_range: (Position::new(0, 0), Position::new(0, 3)),
    };
    let eff = gm.pointer_down(PointerDownInput {
        target,
        shift: false,
        ctrl: true,
        current_anchor: Position::new(0, 0),
        x: 10,
        y: 10,
        now_ms: 100,
    });
    assert_eq!(eff.open_footnote, Some(0));
    assert!(eff.clear_marked_range);

    // Clamping snaps out of interior of atomic ref.
    let mut clamp_doc = SlotDocument::from_markdown("a[^12]b");
    clamp_doc.set_cursor(Position::new(0, 3), false);
    assert_ne!(
        clamp_doc.selection(),
        Selection::collapsed(Position::new(0, 3))
    );
    clamp_doc.assert_invariants();
}

#[test]
fn paste_markdown_splicing_code_guards_and_raw_fixes() {
    use scratchpad_core::{MAX_MARKDOWN_PASTE_BYTES, Position, Selection};

    // Outside code, paste_plain_text parses Markdown <= 512 KiB with guarded bare URL pass.
    let mut doc = SlotDocument::new();
    doc.paste_plain_text("- [ ] item\n**bold** https://example.com");
    assert_eq!(
        doc.blocks()[0].kind,
        BlockKind::Checklist {
            indent: 0,
            checked: false
        }
    );
    assert_eq!(doc.blocks()[0].text, "item");
    assert!(doc.blocks()[1].spans[0].marks.contains(InlineMarks::BOLD));
    assert_eq!(
        doc.blocks()[1].link_at(doc.blocks()[1].text.len() - 1),
        Some("https://example.com")
    );
    doc.assert_invariants();

    // Left-prefix splice: non-empty left prefix + non-Paragraph first pasted block keeps left prefix.
    let mut left = SlotDocument::from_markdown("hello");
    left.paste_plain_text("# Heading\nnext");
    assert_eq!(left.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(left.blocks()[0].text, "hello");
    assert_eq!(left.blocks()[1].kind, BlockKind::Heading(1));
    assert_eq!(left.blocks()[1].text, "Heading");
    assert_eq!(left.blocks()[2].text, "next");
    left.assert_invariants();

    // Right-tail splice: non-empty right tail after HR or CodeBlock goes into new trailing Paragraph.
    // (`top\n---` is a CommonMark Setext H2 heading; `top\n***` is a paragraph + HorizontalRule.)
    let mut right_hr = SlotDocument::from_markdown("ab");
    right_hr.set_cursor(Position::new(0, 1), false);
    right_hr.paste_plain_text("top\n***");
    assert_eq!(right_hr.blocks()[0].text, "atop");
    assert_eq!(right_hr.blocks()[1].kind, BlockKind::HorizontalRule);
    assert_eq!(right_hr.blocks()[2].kind, BlockKind::Paragraph);
    assert_eq!(right_hr.blocks()[2].text, "b");
    right_hr.assert_invariants();

    // Paste inside CodeBlock skips Markdown parsing AND preserves language on lines 2..N.
    let mut cb = SlotDocument::from_markdown("```rust\nfn main() {}\n```");
    cb.set_cursor(Position::new(0, 12), false);
    cb.paste_plain_text("\n**not bold**\n- [ ] nope");
    assert!(
        cb.blocks().iter().all(|b| {
            matches!(&b.kind, BlockKind::CodeBlock { language: Some(l) } if l == "rust")
        })
    );
    assert!(cb.blocks().iter().all(|b| b.spans.is_empty()));
    cb.assert_invariants();

    // Paste URL over selection inside CodeBlock or inline CODE falls through to literal insert.
    let mut cb_url = SlotDocument::from_markdown("```rust\nfoo\n```");
    cb_url.select_all();
    let out = cb_url.paste_plain_text("https://example.com");
    assert!(out.mutated);
    assert!(!out.trigger_fired);
    assert_eq!(cb_url.blocks()[0].text, "https://example.com");
    assert!(cb_url.blocks()[0].spans.is_empty());

    let mut code_url = SlotDocument::from_markdown("`foo`");
    code_url.select_all();
    let out2 = code_url.paste_plain_text("https://example.com");
    assert!(out2.mutated);
    assert!(!out2.trigger_fired);
    assert_eq!(code_url.blocks()[0].text, "https://example.com");
    assert_eq!(code_url.blocks()[0].spans[0].marks, InlineMarks::CODE);

    // Inline CODE active_marks skips Markdown parsing on collapsed paste.
    let mut in_code = SlotDocument::new();
    in_code.toggle_mark(InlineMarks::CODE);
    in_code.paste_plain_text("**lit**");
    assert_eq!(in_code.blocks()[0].text, "**lit**");
    assert_eq!(in_code.blocks()[0].spans[0].marks, InlineMarks::CODE);

    // Single-line paste_raw_text inserts with InlineMarks::NONE even if bold active.
    let mut raw = SlotDocument::new();
    raw.toggle_mark(InlineMarks::BOLD);
    raw.paste_raw_text("**raw**");
    assert_eq!(raw.blocks()[0].text, "**raw**");
    assert!(raw.blocks()[0].spans.is_empty());

    // > 512 KiB falls back to literal plain paste.
    let huge = format!("**a**{}", "x".repeat(MAX_MARKDOWN_PASTE_BYTES));
    let mut huge_doc = SlotDocument::new();
    huge_doc.paste_plain_text(&huge);
    assert!(huge_doc.blocks()[0].text.starts_with("**a**"));
    assert!(huge_doc.blocks()[0].spans.is_empty());
    huge_doc.assert_invariants();

    // Non-collapsed selection wholly CODE skips Markdown parsing.
    let mut sel_code = SlotDocument::from_markdown("`hello`");
    sel_code.set_selection_range(
        Position::new(0, 0),
        Position::new(0, 5),
        scratchpad_core::LineAffinity::Downstream,
    );
    assert_eq!(
        sel_code.selection(),
        Selection {
            anchor: Position::new(0, 0),
            head: Position::new(0, 5),
        }
    );
    sel_code.paste_plain_text("**lit**");
    assert_eq!(sel_code.blocks()[0].text, "**lit**");
    assert_eq!(sel_code.blocks()[0].spans[0].marks, InlineMarks::CODE);
}

#[test]
fn apply_link_multispan_collapsed_and_code_hr_noop() {
    use scratchpad_core::Position;

    // Pure no-op inside CodeBlock (no undo push, no dirty).
    let mut cb = SlotDocument::from_markdown("```rs\nlet x = 1;\n```");
    assert!(!cb.apply_link("https://example.com"));
    assert!(!cb.is_dirty());
    assert!(!cb.undo());

    // Pure no-op on HR-only selection.
    let mut hr = SlotDocument::from_markdown("---");
    assert_eq!(hr.blocks()[0].kind, BlockKind::HorizontalRule);
    assert!(!hr.apply_link("https://example.com"));
    assert!(!hr.is_dirty());
    assert!(!hr.undo());

    // Collapsed caret inside multi-span formatted link updates ALL contiguous spans sharing URL.
    let mut doc = SlotDocument::from_markdown("[foo **bar** baz](https://old.example)");
    doc.set_cursor(Position::new(0, 5), false);
    assert!(doc.apply_link("https://new.example"));
    assert_eq!(doc.blocks()[0].text, "foo bar baz");
    assert_eq!(doc.to_markdown(), "[foo **bar** baz](https://new.example)");
    doc.assert_invariants();
}

#[test]
fn parser_dos_linear_scanners_and_max_doc_bytes() {
    use scratchpad_core::MAX_DOC_BYTES;
    use std::time::Instant;

    let start = Instant::now();
    let _ = from_markdown(&"*a*".repeat(170_000));
    let _ = from_markdown(&format!("{} ]x", "[".repeat(50_000)));
    let _ = from_markdown(&"[a](javascript:x)".repeat(30_000));
    let _ = from_markdown(&"*".repeat(500_000));
    let _ = from_markdown(&"~".repeat(500_000));
    let mut ticks = String::new();
    for k in 1..=250 {
        ticks.push_str(&"`".repeat(k));
        ticks.push(' ');
    }
    let _ = from_markdown(&ticks);
    let _ = from_markdown(&"<".repeat(200_000));
    // Finding 1: 500 KiB of unclosed "[^" must stay O(n), never O(n^2).
    let _ = from_markdown(&"[^".repeat(250_000));
    // Review #2 Finding 1: 400 KiB of "[a](" + ")" must stay O(n) with zero churn.
    let mut bad_links = "[a](".repeat(100_000);
    bad_links.push(')');
    let _ = from_markdown(&bad_links);
    assert!(
        start.elapsed().as_secs_f32() < 5.0,
        "pathological parser inputs too slow: {:?}",
        start.elapsed()
    );

    // Cumulative serialized MAX_DOC_BYTES cap prevents overshoot without corrupting doc.
    let mut doc = SlotDocument::new();
    let chunk = "a".repeat(MAX_DOC_BYTES / 2);
    assert!(doc.paste_raw_text(&chunk).mutated);
    assert!(doc.paste_raw_text(&chunk).mutated);
    let before_len = doc.to_markdown().len();
    let ov_raw = doc.paste_raw_text("overflow");
    assert!(!ov_raw.mutated && ov_raw.limit_exceeded);
    let ov_ins = doc.insert_text("overflow");
    assert!(!ov_ins.mutated && ov_ins.limit_exceeded);
    let ov_nl = doc.insert_newline();
    assert!(!ov_nl.mutated && ov_nl.limit_exceeded);
    assert!(!doc.indent());
    let ov_ime = doc.replace_global_utf16_range(None, "overflow");
    assert!(!ov_ime.mutated && ov_ime.limit_exceeded);
    let ov_mark = doc.replace_and_mark_global_utf16_range(None, "overflow", None);
    assert!(!ov_mark.mutated && ov_mark.limit_exceeded);
    // Toggle block kind / bold near cap must not push serialized bytes over MAX_DOC_BYTES.
    doc.select_all();
    assert!(!doc.toggle_block_kind(BlockKind::Checklist {
        indent: 0,
        checked: false,
    }));
    assert!(!doc.toggle_mark(InlineMarks::BOLD));
    assert_eq!(doc.to_markdown().len(), before_len);
    doc.assert_invariants();

    // Finding 3: Shrinking edit at cap must succeed.
    let mut shrink_doc = SlotDocument::new();
    assert!(shrink_doc.paste_raw_text(&chunk).mutated);
    assert!(shrink_doc.paste_raw_text(&chunk).mutated);
    shrink_doc.set_selection_range(
        scratchpad_core::Position::new(0, 0),
        scratchpad_core::Position::new(0, MAX_DOC_BYTES / 2),
        scratchpad_core::LineAffinity::Downstream,
    );
    let shrunk = shrink_doc.paste_plain_text("hi");
    assert!(shrunk.mutated && !shrunk.limit_exceeded);
    assert!(shrink_doc.to_markdown().len() < MAX_DOC_BYTES);
    shrink_doc.assert_invariants();

    // Finding 3: Oversize pre-cap clipboard rejected without corrupting doc.
    let mut pre = SlotDocument::new();
    let too_big = "a".repeat(MAX_DOC_BYTES + 1024);
    let rej = pre.paste_plain_text(&too_big);
    assert!(!rej.mutated && rej.limit_exceeded);
    assert_eq!(pre.to_markdown(), "");
}

#[test]
fn review_fixes_code_fence_footnote_multiblock_link_and_url_cap() {
    use scratchpad_core::{ApplyLinkOutcome, Position};

    // Finding 2: Paragraph containing ``` followed by atomic FootnoteRef + Enter must clear
    // footnote_refs (no OOB panic).
    let mut fence_fn = SlotDocument::from_markdown("[^1]");
    assert_eq!(fence_fn.blocks()[0].footnote_refs.len(), 1);
    fence_fn.set_cursor(Position::new(0, 0), false);
    fence_fn.paste_raw_text("```");
    assert_eq!(fence_fn.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(fence_fn.blocks()[0].text, "```[1]");
    assert_eq!(fence_fn.blocks()[0].footnote_refs.len(), 1);
    fence_fn.set_cursor(Position::new(0, fence_fn.blocks()[0].text.len()), false);
    assert!(fence_fn.insert_newline().mutated);
    assert!(fence_fn.blocks()[0].footnote_refs.is_empty());
    fence_fn.assert_invariants();
    let _ = fence_fn.to_markdown();

    // Finding 4: Multi-block selection across `code` + plain must link plain block.
    let mut mb = SlotDocument::from_markdown("`code`\nplain");
    mb.select_all();
    assert_eq!(
        mb.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::Applied
    );
    assert_eq!(mb.blocks()[1].link_at(0), Some("https://example.com"));
    mb.assert_invariants();

    // Finding 5: Distinct ApplyLinkOutcome variants.
    let mut cb = SlotDocument::from_markdown("```rs\nlet x = 1;\n```");
    assert_eq!(
        cb.apply_link_checked("javascript:alert(1)"),
        ApplyLinkOutcome::InvalidUrl
    );
    assert_eq!(
        cb.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::NotAllowedInContext
    );
    let mut hr = SlotDocument::from_markdown("---");
    assert_eq!(
        hr.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::NotAllowedInContext
    );
    let mut full = SlotDocument::new();
    let half = "a".repeat(scratchpad_core::MAX_DOC_BYTES / 2);
    assert!(full.paste_raw_text(&half).mutated);
    assert!(full.paste_raw_text(&half).mutated);
    assert_eq!(
        full.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::LimitExceeded
    );

    // Finding 7: Single URL length cap (8192 bytes).
    let ok_url = format!("https://example.com/{}", "a".repeat(8192 - 20));
    assert_eq!(ok_url.len(), 8192);
    assert!(scratchpad_core::editor::is_safe_url(&ok_url));
    let long_url = format!("https://example.com/{}", "a".repeat(8192));
    assert!(!scratchpad_core::editor::is_safe_url(&long_url));
}

#[test]
fn review2_undo_limits_live_triggers_footnotes_and_email_cap() {
    use scratchpad_core::{LineAffinity, MAX_DOC_BYTES, MAX_URL_BYTES, Position};

    // Finding 2a: CheckedEdit + secondary undo on >8 MiB doc with undo_stack.len() < 256.
    let mut big = SlotDocument::new();
    let nine_mib = "x".repeat(9 * 1024 * 1024);
    assert!(big.paste_raw_text(&nine_mib).mutated);
    assert!(big.insert_newline().mutated);
    assert!(big.paste_raw_text("---foo").mutated);
    big.set_selection_range(
        Position::new(1, 3),
        Position::new(1, 6),
        LineAffinity::Downstream,
    );
    let hr = big.insert_newline();
    assert!(hr.mutated && hr.trigger_fired);
    assert_eq!(big.blocks()[1].kind, BlockKind::HorizontalRule);
    assert!(big.undo());
    assert_eq!(big.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(big.blocks()[1].text, "---");
    assert!(big.undo());
    assert_eq!(big.blocks()[1].kind, BlockKind::Paragraph);
    assert_eq!(big.blocks()[1].text, "---foo");
    big.assert_invariants();

    // Finding 2b: Same when undo_stack is at MAX_UNDO_ENTRIES (256) — no order inversion.
    let mut full_undo = SlotDocument::new();
    for _ in 0..260 {
        assert!(full_undo.insert_text("a").mutated);
    }
    assert!(full_undo.insert_newline().mutated);
    assert!(full_undo.paste_raw_text(&nine_mib).mutated);
    assert!(full_undo.insert_newline().mutated);
    assert!(full_undo.paste_raw_text("---foo").mutated);
    full_undo.set_selection_range(
        Position::new(2, 3),
        Position::new(2, 6),
        LineAffinity::Downstream,
    );
    let hr2 = full_undo.insert_newline();
    assert!(hr2.mutated && hr2.trigger_fired);
    assert_eq!(full_undo.blocks()[2].kind, BlockKind::HorizontalRule);
    assert!(full_undo.undo());
    assert_eq!(full_undo.blocks()[2].kind, BlockKind::Paragraph);
    assert_eq!(full_undo.blocks()[2].text, "---");
    assert!(full_undo.undo());
    assert_eq!(full_undo.blocks()[2].kind, BlockKind::Paragraph);
    assert_eq!(full_undo.blocks()[2].text, "---foo");
    full_undo.assert_invariants();

    // Finding 2c: Rejected insert_newline (triggering secondary undo branch) at MAX_DOC_BYTES
    // with 256 undo entries must not leak an intermediate snapshot onto undo_stack.
    let mut cap_undo = SlotDocument::new();
    for _ in 0..260 {
        assert!(cap_undo.insert_text("a").mutated);
    }
    let filler_len = MAX_DOC_BYTES - cap_undo.to_markdown().len() - 6; // "z" + "\n" + "\\```"
    assert!(cap_undo.paste_raw_text(&"b".repeat(filler_len)).mutated);
    assert!(cap_undo.insert_text("z").mutated);
    assert!(cap_undo.insert_newline().mutated);
    let pre_fence_len = cap_undo.to_markdown().len();
    assert!(cap_undo.paste_raw_text("```").mutated);
    let at_cap_len = cap_undo.to_markdown().len();
    assert_eq!(at_cap_len, MAX_DOC_BYTES);
    let rejected_nl = cap_undo.insert_newline();
    assert!(!rejected_nl.mutated && rejected_nl.limit_exceeded);
    assert_eq!(cap_undo.to_markdown().len(), MAX_DOC_BYTES);
    assert!(cap_undo.undo());
    assert_eq!(cap_undo.to_markdown().len(), pre_fence_len);
    cap_undo.assert_invariants();

    // Finding 3: Live block trigger at MAX_DOC_BYTES (serialized "\[\] ") must not overflow
    // via Checklist conversion ("- [ ] " is +1 byte).
    let mut live_cap = SlotDocument::new();
    let pad = "a".repeat(MAX_DOC_BYTES - 5);
    assert!(live_cap.paste_raw_text(&pad).mutated);
    live_cap.set_cursor(Position::new(0, 0), false);
    assert!(live_cap.insert_text("[").mutated);
    assert!(live_cap.insert_text("]").mutated);
    let sp = live_cap.insert_text(" ");
    assert!(sp.mutated);
    assert_eq!(live_cap.blocks()[0].kind, BlockKind::Paragraph);
    assert_eq!(live_cap.to_markdown().len(), MAX_DOC_BYTES);
    live_cap.assert_invariants();

    // Finding 4: paste_plain_text URL-wrap LimitExceeded preserves selected prose.
    let mut wrap_cap = SlotDocument::new();
    let prose = "selected prose phrase ".repeat(10); // > 200 bytes
    let wrap_pad = "p".repeat(MAX_DOC_BYTES - prose.len());
    assert!(wrap_cap.paste_raw_text(&wrap_pad).mutated);
    assert!(wrap_cap.paste_raw_text(&prose).mutated);
    wrap_cap.set_selection_range(
        Position::new(0, wrap_pad.len()),
        Position::new(0, wrap_pad.len() + prose.len()),
        LineAffinity::Downstream,
    );
    let wrap_res = wrap_cap.paste_plain_text("https://example.com/wrap");
    assert!(!wrap_res.mutated && wrap_res.limit_exceeded);
    assert!(wrap_cap.blocks()[0].text.ends_with(&prose));
    wrap_cap.assert_invariants();

    // Finding 4: checked helpers report limit_exceeded at cap.
    wrap_cap.select_all();
    let tb = wrap_cap.toggle_block_kind_checked(BlockKind::Checklist {
        indent: 0,
        checked: false,
    });
    assert!(!tb.mutated && tb.limit_exceeded);
    let tm = wrap_cap.toggle_mark_checked(InlineMarks::BOLD);
    assert!(!tm.mutated && tm.limit_exceeded);
    wrap_cap.set_cursor(Position::new(0, 0), false);
    let ti = wrap_cap.indent_checked();
    assert!(!ti.mutated && ti.limit_exceeded);

    // Finding 5a: Merging a Paragraph with FootnoteRef into a CodeBlock clears footnote_refs.
    let mut merge_bs = SlotDocument::from_markdown("```rs\ncode\n```\n[^1] ref");
    merge_bs.set_cursor(Position::new(1, 0), false);
    assert!(merge_bs.backspace().mutated);
    assert!(matches!(
        merge_bs.blocks()[0].kind,
        BlockKind::CodeBlock { .. }
    ));
    assert!(merge_bs.blocks()[0].footnote_refs.is_empty());
    merge_bs.assert_invariants();

    let mut merge_del = SlotDocument::from_markdown("```rs\ncode\n```\n[^1] ref");
    merge_del.set_cursor(Position::new(0, merge_del.blocks()[0].text.len()), false);
    assert!(merge_del.delete().mutated);
    assert!(matches!(
        merge_del.blocks()[0].kind,
        BlockKind::CodeBlock { .. }
    ));
    assert!(merge_del.blocks()[0].footnote_refs.is_empty());
    merge_del.assert_invariants();

    // Finding 5b: Paragraph starting with atomic FootnoteRef followed by `: hello` or `:`
    // round-trips as Paragraph (never coerced to FootnoteDef).
    for sample in ["[^1]: hello", "[^1]:"] {
        let mut p = SlotDocument::from_markdown("[^1]");
        p.set_cursor(Position::new(0, p.blocks()[0].text.len()), false);
        let tail = sample.strip_prefix("[^1]").unwrap();
        assert!(p.paste_raw_text(tail).mutated);
        assert_eq!(p.blocks()[0].kind, BlockKind::Paragraph);
        assert_eq!(p.blocks()[0].footnote_refs.len(), 1);
        let md = p.to_markdown();
        let reloaded = from_markdown(&md);
        assert_eq!(reloaded[0].kind, BlockKind::Paragraph, "md={md:?}");
        assert_eq!(reloaded[0].footnote_refs.len(), 1, "md={md:?}");
        assert_eq!(reloaded[0].text, p.blocks()[0].text, "md={md:?}");
    }

    // Finding 6: Oversized angle-bracket email autolink (> MAX_URL_BYTES with mailto:) is rejected.
    let long_local = "a".repeat(MAX_URL_BYTES);
    let email_md = format!("<{long_local}@example.com>");
    let email_blocks = from_markdown(&email_md);
    assert!(
        email_blocks[0].spans.iter().all(|s| s.link.is_none()),
        "oversized email autolink must not become a link span"
    );
}

#[test]
fn space_keystroke_at_full_undo_stack_does_not_evict_or_shrink() {
    // 1 edit ("hello") + 255 single-char edits = 256 undo entries (MAX_UNDO_ENTRIES).
    let mut doc = SlotDocument::new();
    assert!(doc.insert_text("hello").mutated);
    for _ in 0..255 {
        assert!(doc.insert_text("x").mutated);
    }
    // Typing Space on a non-URL word triggers try_autolink_trailing_url; it must not push/evict/pop
    // undo_stack (would shrink from 256 to 255 and drop an older entry).
    let sp = doc.insert_text(" ");
    assert!(sp.mutated && !sp.trigger_fired);
    doc.assert_invariants();

    let mut undos = 0usize;
    while doc.undo() {
        undos += 1;
    }
    assert_eq!(undos, 256, "expected full 256-entry undo depth after Space");
    doc.assert_invariants();

    // Real bare URL followed by Space must still autolink and undo cleanly.
    let mut url_doc = SlotDocument::new();
    assert!(url_doc.insert_text("https://example.com").mutated);
    let url_sp = url_doc.insert_text(" ");
    assert!(url_sp.mutated && url_sp.trigger_fired);
    assert_eq!(url_doc.blocks()[0].link_at(0), Some("https://example.com"));
    assert!(url_doc.undo());
    assert_eq!(url_doc.blocks()[0].link_at(0), None);
    assert_eq!(url_doc.blocks()[0].text, "https://example.com ");
    assert!(url_doc.undo());
    assert_eq!(url_doc.blocks()[0].text, "https://example.com");
    url_doc.assert_invariants();
}

#[test]
fn apply_link_collapsed_inside_inline_code_is_rejected() {
    use scratchpad_core::{ApplyLinkOutcome, Position};

    let mut doc = SlotDocument::from_markdown("`inline code` plain");
    doc.set_cursor(Position::new(0, 4), false);
    assert_eq!(
        doc.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::NotAllowedInContext
    );
    assert_eq!(doc.blocks()[0].text, "inline code plain");

    // Even if active_marks has CODE toggled off while caret is strictly inside the span,
    // inserting a link must not split the inline code span.
    doc.toggle_mark(InlineMarks::CODE);
    assert_eq!(
        doc.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::NotAllowedInContext
    );
    assert_eq!(doc.blocks()[0].text, "inline code plain");

    // Outside the inline code span, inserting a link succeeds.
    doc.set_cursor(Position::new(0, 0), false);
    doc.toggle_mark(InlineMarks::CODE);
    assert_eq!(
        doc.apply_link_checked("https://example.com"),
        ApplyLinkOutcome::Applied
    );
    assert_eq!(doc.blocks()[0].link_at(0), Some("https://example.com"));
    doc.assert_invariants();
}

#[test]
fn section5_full_parity_headings_setext_blockquotes_callouts_indented_code() {
    use scratchpad_core::{CalloutKind, Position, to_plain_text};

    // H4-H6 ATX headings + live triggers
    let md = "#### H4\n##### H5\n###### H6";
    let blocks = from_markdown(md);
    assert_eq!(blocks[0].kind, BlockKind::Heading(4));
    assert_eq!(blocks[1].kind, BlockKind::Heading(5));
    assert_eq!(blocks[2].kind, BlockKind::Heading(6));
    assert_eq!(to_markdown(&blocks), md);

    let mut typed = SlotDocument::new();
    for ch in "#### ".chars() {
        typed.insert_text(&ch.to_string());
    }
    assert_eq!(typed.blocks()[0].kind, BlockKind::Heading(4));
    typed.assert_invariants();

    // Setext headings vs HorizontalRule disambiguation
    let setext = from_markdown("Title 1\n===\nTitle 2\n---\n\n---\nPara\n***");
    assert_eq!(setext[0].kind, BlockKind::Heading(1));
    assert_eq!(setext[0].text, "Title 1");
    assert_eq!(setext[1].kind, BlockKind::Heading(2));
    assert_eq!(setext[1].text, "Title 2");
    assert_eq!(setext[2].kind, BlockKind::Paragraph);
    assert_eq!(setext[3].kind, BlockKind::HorizontalRule);
    assert_eq!(setext[4].kind, BlockKind::Paragraph);
    assert_eq!(setext[4].text, "Para");
    assert_eq!(setext[5].kind, BlockKind::HorizontalRule);
    let ser = to_markdown(&setext);
    assert_eq!(to_markdown(&from_markdown(&ser)), ser);

    // Nested blockquotes (`>> `, `>>> `) + leading `>` escaping + Tab/Backspace depth
    let bq = from_markdown("> one\n>> two\n> > > three");
    assert_eq!(bq[0].kind, BlockKind::Blockquote { depth: 1 });
    assert_eq!(bq[1].kind, BlockKind::Blockquote { depth: 2 });
    assert_eq!(bq[2].kind, BlockKind::Blockquote { depth: 3 });
    assert_eq!(to_markdown(&bq), "> one\n>> two\n>>> three");

    let mut bq_doc = SlotDocument::from_markdown("> hello");
    bq_doc.set_cursor(Position::new(0, 0), false);
    bq_doc.indent();
    assert_eq!(bq_doc.blocks()[0].kind, BlockKind::Blockquote { depth: 2 });
    bq_doc.backspace();
    assert_eq!(bq_doc.blocks()[0].kind, BlockKind::Blockquote { depth: 1 });
    bq_doc.assert_invariants();

    // Callouts / Admonitions (all 5 kinds + contiguous different kinds + plain text)
    let callout_md = "> [!NOTE]\n> First line\n> Second line\n> [!WARNING]\n> Watch out";
    let cb = from_markdown(callout_md);
    assert_eq!(cb.len(), 3);
    assert_eq!(
        cb[0].kind,
        BlockKind::Callout {
            kind: CalloutKind::Note
        }
    );
    assert_eq!(
        cb[1].kind,
        BlockKind::Callout {
            kind: CalloutKind::Note
        }
    );
    assert_eq!(
        cb[2].kind,
        BlockKind::Callout {
            kind: CalloutKind::Warning
        }
    );
    assert_eq!(to_markdown(&cb), callout_md);
    assert!(to_plain_text(&cb).contains("[NOTE] First line"));
    assert!(to_plain_text(&cb).contains("[WARNING] Watch out"));

    // 4-space indented code vs 4-space nested list (`MAX_LIST_INDENT`)
    let ind = from_markdown(
        "    let x = 1;\n\n    - nested bullet\n    1. nested num\n    - [x] nested check",
    );
    assert_eq!(ind[0].kind, BlockKind::CodeBlock { language: None });
    assert_eq!(ind[0].text, "let x = 1;");
    assert_eq!(ind[2].kind, BlockKind::BulletList { indent: 2 });
    assert_eq!(ind[3].kind, BlockKind::NumberedList { indent: 2 });
    assert_eq!(
        ind[4].kind,
        BlockKind::Checklist {
            indent: 2,
            checked: true
        }
    );
    let ind_ser = to_markdown(&ind);
    assert_eq!(to_markdown(&from_markdown(&ind_ser)), ind_ser);
}

#[test]
fn section5_full_parity_footnotes_math_html_hard_breaks() {
    use scratchpad_core::Position;

    // Multi-paragraph / indented footnote definitions
    let fn_md = "Text[^1]\n[^1]: First para.\n\n    Second para.\n    Third line.";
    let blocks = from_markdown(fn_md);
    assert_eq!(
        blocks[1].kind,
        BlockKind::FootnoteDef { id: "1".to_owned() }
    );
    assert_eq!(blocks[2].kind, BlockKind::Paragraph);
    assert_eq!(
        blocks[3].kind,
        BlockKind::FootnoteCont { id: "1".to_owned() }
    );
    assert_eq!(
        blocks[4].kind,
        BlockKind::FootnoteCont { id: "1".to_owned() }
    );
    assert_eq!(to_markdown(&blocks), fn_md);

    // Shift+Enter inside FootnoteDef creates FootnoteCont
    let mut fn_doc = SlotDocument::from_markdown("[^a]: body");
    fn_doc.set_cursor(Position::new(0, 4), false);
    fn_doc.insert_soft_break();
    assert_eq!(
        fn_doc.blocks()[1].kind,
        BlockKind::FootnoteCont { id: "a".to_owned() }
    );
    fn_doc.assert_invariants();

    // Block math (`$$...$$`) + dynamic fence escalation + live trigger
    let math_md = "$$\nE = mc^2\n$$";
    let mb = from_markdown(math_md);
    assert_eq!(mb.len(), 1);
    assert_eq!(mb[0].kind, BlockKind::MathBlock);
    assert_eq!(mb[0].text, "E = mc^2");
    assert_eq!(to_markdown(&mb), math_md);

    let esc_math = vec![Block::new(BlockKind::MathBlock, "$$")];
    let esc_md = to_markdown(&esc_math);
    assert!(esc_md.starts_with("$$$\n"));
    assert_eq!(from_markdown(&esc_md), esc_math);

    // Block raw HTML (strictly inert, round-trips losslessly)
    let html_md = "<div class=\"box\">\n<script>alert(1)</script>\n</div>";
    let hb = from_markdown(html_md);
    assert!(hb.iter().all(|b| b.kind == BlockKind::HtmlBlock));
    assert_eq!(to_markdown(&hb), html_md);

    // Hard line breaks (two trailing spaces and trailing `\`)
    let hbr = from_markdown("line one  \nline two\\\nline three");
    assert!(hbr[0].hard_break);
    assert_eq!(hbr[0].text, "line one");
    assert!(hbr[1].hard_break);
    assert_eq!(hbr[1].text, "line two");
    assert!(!hbr[2].hard_break);
    let hbr_ser = to_markdown(&hbr);
    assert_eq!(hbr_ser, "line one  \nline two  \nline three");
    assert_eq!(to_markdown(&from_markdown(&hbr_ser)), hbr_ser);
}

#[test]
fn section5_full_parity_inline_underscore_math_emoji_images_reflinks_html() {
    use scratchpad_core::is_safe_image_source;

    // Underscore emphasis + intraword preservation
    let under = from_markdown("foo_bar_baz _italic_ __bold__");
    assert_eq!(under[0].text, "foo_bar_baz italic bold");
    assert!(
        under[0]
            .spans
            .iter()
            .any(|s| s.marks.contains(InlineMarks::ITALIC))
    );
    assert!(
        under[0]
            .spans
            .iter()
            .any(|s| s.marks.contains(InlineMarks::BOLD))
    );
    let under_ser = to_markdown(&under);
    assert_eq!(under_ser, "foo_bar_baz *italic* **bold**");
    assert_eq!(to_markdown(&from_markdown(&under_ser)), under_ser);

    // Inline math `$...$` vs currency `$5`
    let im = from_markdown("Costs $5 and $x^2 + y_1$ works.");
    assert_eq!(im[0].text, "Costs $5 and x^2 + y_1 works.");
    assert!(im[0].spans.iter().any(|s| s.marks == InlineMarks::MATH));
    let im_ser = to_markdown(&im);
    assert_eq!(to_markdown(&from_markdown(&im_ser)), im_ser);

    // Emoji shortcodes `:smile:` (atomic + lossless round-trip + adjacency guard)
    let em = from_markdown("Hello :smile: and :rocket:!");
    assert_eq!(em[0].text, "Hello 😄 and 🚀!");
    assert_eq!(em[0].emojis.len(), 2);
    assert_eq!(to_markdown(&em), "Hello :smile: and :rocket:!");

    // Images (`![alt](url)`, `![alt](url "title")`, `![alt][ref]`) + security validation
    let img = from_markdown(
        "See ![diagram](https://example.com/a.png \"Arch\") and ![local](assets/pic.png)",
    );
    assert_eq!(img[0].images.len(), 2);
    assert_eq!(img[0].images[0].alt, "diagram");
    assert_eq!(img[0].images[0].title.as_deref(), Some("Arch"));
    assert_eq!(img[0].images[1].url, "assets/pic.png");
    let img_ser = to_markdown(&img);
    assert_eq!(to_markdown(&from_markdown(&img_ser)), img_ser);

    // Unsafe image sources rejected
    for bad in [
        "javascript:alert(1)",
        "data:image/png;base64,AAA",
        "file:///etc/passwd.png",
        "../secret.png",
        "a/../../b.png",
        r"foo\..\bar.png",
        "C:/Windows/win.png",
        "CON.png",
        "dir/NUL.jpg",
        "icon.svg",
        "mailto:a@b.com",
    ] {
        assert!(!is_safe_image_source(bad), "should reject {bad:?}");
    }

    // Reference-style links (`[text][ref]`, `[text][]`, `[ref]`)
    let refs = from_markdown(
        "[docs][d] and [d] and [Rust][]\n[d]: https://example.com/d \"Docs\"\n[rust]: https://rust-lang.org",
    );
    assert_eq!(refs[0].spans.len(), 3);
    assert_eq!(
        refs[0].spans[0].link.as_deref(),
        Some("https://example.com/d")
    );
    assert_eq!(
        refs[0].spans[2].link.as_deref(),
        Some("https://rust-lang.org")
    );
    assert!(matches!(refs[1].kind, BlockKind::LinkRefDef { .. }));
    let refs_ser = to_markdown(&refs);
    assert_eq!(to_markdown(&from_markdown(&refs_ser)), refs_ser);

    // Inline raw HTML (`<span>`, `<br>`, `<!-- comment -->`)
    let raw = from_markdown("Hello <span class=\"x\">world</span><br><!-- note -->");
    assert!(
        raw[0]
            .spans
            .iter()
            .any(|s| s.marks == InlineMarks::RAW_HTML)
    );
    let raw_ser = to_markdown(&raw);
    assert_eq!(
        raw_ser,
        "Hello <span class=\"x\">world</span><br><!-- note -->"
    );
    assert_eq!(to_markdown(&from_markdown(&raw_ser)), raw_ser);
}

#[test]
fn section5_full_parity_gfm_tables_and_pathological_dos_bounds() {
    use scratchpad_core::{Position, TableAlign, to_plain_text};
    use std::time::Instant;

    let tbl_md = "| Name | Score | Notes |\n| :--- | :---: | ---: |\n| Alice | **10** | a\\|b |\n| Bob | `9` | ok |";
    let blocks = from_markdown(tbl_md);
    assert_eq!(blocks.len(), 3);
    assert_eq!(
        blocks[0].kind,
        BlockKind::TableRow {
            is_header: true,
            alignments: vec![TableAlign::Left, TableAlign::Center, TableAlign::Right],
        }
    );
    assert_eq!(blocks[1].text, "Alice\t10\ta|b");
    assert_eq!(to_markdown(&blocks), tbl_md);
    assert_eq!(
        to_plain_text(&blocks),
        "Name | Score | Notes\nAlice | 10 | a|b\nBob | 9 | ok"
    );

    // Keyboard navigation & editing inside table (`Tab`, `Shift+Tab`, `Enter`, `Backspace`)
    let mut doc = SlotDocument::from_markdown(tbl_md);
    doc.set_cursor(Position::new(1, 0), false);
    doc.indent(); // moves to cell 1 ("10")
    assert_eq!(doc.selection().head, Position::new(1, 6));
    doc.backspace(); // at cell start right after \t: jumps to end of cell 0 without deleting \t
    assert_eq!(doc.selection().head, Position::new(1, 5));
    doc.assert_invariants();

    // Paragraph containing `|` immediately after table stays Paragraph
    let mut after_tbl = SlotDocument::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
    after_tbl.set_cursor(Position::new(1, after_tbl.blocks()[1].text.len()), false);
    after_tbl.insert_newline(); // empty row
    after_tbl.insert_newline(); // exits table to Paragraph
    after_tbl.insert_text("x | y");
    let after_md = after_tbl.to_markdown();
    assert_eq!(to_markdown(&from_markdown(&after_md)), after_md);
    after_tbl.assert_invariants();

    // 100 KiB pathological inputs must parse in < 50 ms each (O(n) guarantee).
    let payloads: [(&str, String); 6] = [
        ("unclosed_underscore", "_a ".repeat(34_000)),
        ("unclosed_dollar_digit", "$a$5 ".repeat(20_000)),
        ("unclosed_html_comment", "<!-- ".repeat(20_000)),
        (
            "unclosed_nested_brackets",
            "[a ".repeat(34_000) + "[ok][ok]\n[ok]: https://example.com",
        ),
        ("deep_blockquotes", "> ".repeat(50_000)),
        (
            "wide_malformed_table",
            "| a ".repeat(25_000) + "\n" + &"| --- ".repeat(25_000),
        ),
    ];
    for (name, payload) in payloads {
        let t0 = Instant::now();
        let parsed = from_markdown(&payload);
        let elapsed = t0.elapsed();
        assert!(!parsed.is_empty());
        assert!(
            elapsed.as_millis() < 250, // generous debug-mode bound; release benchmark enforces < 50 ms
            "pathological payload {name} took {elapsed:?}"
        );
    }
}

#[test]
fn security_raw_html_image_sources_amplification_and_redos_hardening() {
    use scratchpad_core::is_safe_image_source;
    use std::time::Instant;

    // 1. Raw HTML payloads stay strictly inert without creating links or InlineImages.
    for md in [
        "<script>alert(1)</script>",
        "<img src=\"https://evil.test/x.png\" onerror=\"alert(1)\">",
        "<!-- <script>alert(1)</script> -->",
        "<iframe src=\"https://evil.test\"></iframe>",
        "<svg onload=\"alert(1)\"><script>alert(1)</script></svg>",
        "prefix <img src=x onerror=alert(1)> suffix",
        "[<script>alert(1)</script>](https://example.com)",
    ] {
        let blocks = from_markdown(md);
        for b in &blocks {
            assert!(b.images.is_empty(), "raw HTML parsed as image: {md:?}");
            for sp in &b.spans {
                if sp.marks.contains(InlineMarks::RAW_HTML) {
                    assert!(sp.link.is_none(), "RAW_HTML carried link: {md:?}");
                }
            }
        }
        let rt = to_markdown(&blocks);
        assert_eq!(to_markdown(&from_markdown(&rt)), rt, "drift on {md:?}");
    }

    // 2. Image source traversal, Windows superscript device names, ADS, BiDi, and schemes rejected.
    for bad in [
        "../secret.png",
        "assets/../../secret.png",
        "..\\/secret.png",
        r"assets\pic.png",
        "/etc/passwd.png",
        "C:/Windows/win.png",
        "file:///etc/passwd.png",
        "data:image/png;base64,AAAA",
        "javascript:alert(1).png",
        "assets/CON.png",
        "assets/COM0.png",
        "assets/COM\u{00B9}.png",
        "assets/LPT\u{00B2}.png",
        "assets/pic.png:ads",
        "assets/pic.png.",
        "assets/pic.svg",
        "assets/\u{202E}gnp.exe",
    ] {
        assert!(!is_safe_image_source(bad), "expected reject for {bad:?}");
        let blocks = from_markdown(&format!("![alt]({bad})"));
        assert!(blocks[0].images.is_empty(), "unsafe image parsed: {bad:?}");
    }

    // 3. Span-splitting ref-link amplification bomb bounded by MAX_EXPANDED_REF_LINK_BYTES.
    let long_url = format!("https://example.com/{}", "a".repeat(8000));
    let styled_label = "a*b*".repeat(250);
    let mut bomb = format!("[r]: {long_url}\n");
    for _ in 0..100 {
        bomb.push_str(&format!("[{styled_label}][r] "));
    }
    let blocks = from_markdown(&bomb);
    let total_link_bytes: usize = blocks
        .iter()
        .flat_map(|b| b.spans.iter())
        .filter_map(|s| s.link.as_deref().map(str::len))
        .sum();
    assert!(
        total_link_bytes <= scratchpad_core::MAX_EXPANDED_REF_LINK_BYTES * 2,
        "ref-link span-splitting amplification exceeded cap: {total_link_bytes}"
    );

    // 4. Expanded ref-image paste cannot bypass MAX_DOC_BYTES.
    let img_url = format!("https://example.com/{}.png", "a".repeat(8000));
    let title = "t".repeat(1000);
    let mut img_paste = format!("[i]: {img_url} \"{title}\"\n");
    for _ in 0..110 {
        img_paste.push_str("![x][i] ");
    }
    let mut doc = SlotDocument::from_markdown(&"x".repeat(scratchpad_core::MAX_DOC_BYTES - 32_768));
    let outcome = doc.paste_plain_text(&img_paste);
    assert!(
        outcome.limit_exceeded,
        "expanded ref-image paste bypassed MAX_DOC_BYTES"
    );
    assert!(doc.to_markdown().len() <= scratchpad_core::MAX_DOC_BYTES);

    // 5. Distinct-length backticks + wide pipes + HTML PI/Decl/CDATA/quoted attrs + nested image recovery.
    let mut distinct_ticks = String::new();
    for k in 1..=250 {
        for _ in 0..k {
            distinct_ticks.push('`');
        }
        distinct_ticks.push('a');
    }
    let redos_cases: [(&str, String); 7] = [
        ("unclosed_html_pi", "<? ".repeat(20_000)),
        ("unclosed_html_decl", "<!A ".repeat(20_000)),
        ("unclosed_html_cdata", "<![CDATA[ ".repeat(20_000)),
        ("quoted_html_attrs", "<a \"".repeat(20_000)),
        ("wide_table_pipes", "|".repeat(100_000)),
        (
            "wide_table_body",
            format!("| a | b |\n| - | - |\n{}", "|".repeat(100_000)),
        ),
        (
            "distinct_backtick_pipe_scan",
            format!("{distinct_ticks}\n| --- |"),
        ),
    ];
    for (name, payload) in redos_cases {
        let t0 = Instant::now();
        let parsed = from_markdown(&payload);
        let elapsed = t0.elapsed();
        assert!(!parsed.is_empty(), "{name}");
        assert!(elapsed.as_millis() < 250, "{name} took {elapsed:?}");
    }

    // 6. Edge-case regression checks from code review: `![foo ![alt](url)` and `$$a$`.
    let nested_img = from_markdown("![foo ![alt](https://example.com/a.png)");
    assert_eq!(nested_img[0].images.len(), 1);
    assert_eq!(nested_img[0].images[0].alt, "alt");
    let dbl_dollar = from_markdown("$$a$");
    assert!(dbl_dollar[0].spans.is_empty());
    assert_eq!(dbl_dollar[0].text, "$$a$");
}
