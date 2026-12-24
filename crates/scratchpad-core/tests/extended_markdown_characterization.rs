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

    // Footnotes are still deferred to Slice 6.
    let b = from_markdown("[^1]\n[^1]: note");
    assert!(b.iter().all(|blk| blk.kind == BlockKind::Paragraph));
    assert!(b.iter().all(|blk| blk.spans.is_empty()));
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
