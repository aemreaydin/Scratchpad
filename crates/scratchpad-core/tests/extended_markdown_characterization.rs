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
    combo.spans = vec![InlineSpan {
        range: 0..1,
        marks: InlineMarks::STRIKETHROUGH.union(InlineMarks::SUBSCRIPT),
        link: None,
    }];
    let combo_md = to_markdown(&[combo.clone()]);
    assert_eq!(from_markdown(&combo_md), vec![combo]);

    // Existing tilde-fence paragraph still round-trips.
    let tilde_fence = vec![Block::paragraph("~~~cpp")];
    assert_eq!(from_markdown(&to_markdown(&tilde_fence)), tilde_fence);

    // Interior/boundary `=` escaping cases.
    let cases = [
        Block {
            kind: BlockKind::Paragraph,
            text: "foobar".to_owned(),
            spans: vec![InlineSpan {
                range: 0..4,
                marks: InlineMarks::HIGHLIGHT,
                link: None,
            }],
            footnote_refs: Vec::new(),
            word_count: 1,
            char_count: 6,
        },
        {
            let mut b = Block::paragraph("foo=bar");
            b.spans = vec![InlineSpan {
                range: 0..4,
                marks: InlineMarks::HIGHLIGHT,
                link: None,
            }];
            b
        },
        {
            let mut b = Block::paragraph("=");
            b.spans = vec![InlineSpan {
                range: 0..1,
                marks: InlineMarks::HIGHLIGHT,
                link: None,
            }];
            b
        },
        {
            let mut b = Block::paragraph("a=foo");
            b.spans = vec![InlineSpan {
                range: 2..5,
                marks: InlineMarks::HIGHLIGHT,
                link: None,
            }];
            b
        },
        {
            let mut b = Block::paragraph("a=b");
            b.spans = vec![
                InlineSpan {
                    range: 0..2,
                    marks: InlineMarks::BOLD.union(InlineMarks::HIGHLIGHT),
                    link: None,
                },
                InlineSpan {
                    range: 2..3,
                    marks: InlineMarks::HIGHLIGHT,
                    link: None,
                },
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
    both.spans = vec![InlineSpan {
        range: 0..1,
        marks: InlineMarks::SUBSCRIPT.union(InlineMarks::SUPERSCRIPT),
        link: None,
    }];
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
        .map(|i| InlineSpan {
            range: (i * 2)..(i * 2 + 1),
            marks: InlineMarks::BOLD,
            link: None,
        })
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
    let mut right_hr = SlotDocument::from_markdown("ab");
    right_hr.set_cursor(Position::new(0, 1), false);
    right_hr.paste_plain_text("top\n---");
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
