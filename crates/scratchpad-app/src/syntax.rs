use crate::theme::SyntaxPalette;
use gpui_kit::Rgba;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxLang {
    Plain,
    Rust,
    Cpp,
    Js,
    Json,
    Toml,
    Yaml,
    Sql,
    Shell,
    Python,
    Html,
    Css,
    Markdown,
}

impl SyntaxLang {
    pub fn from_tag(tag: Option<&str>) -> Self {
        let Some(raw) = tag else {
            return Self::Plain;
        };
        let norm = raw.trim();
        let eq = |s: &str| norm.eq_ignore_ascii_case(s);
        if eq("rs") || eq("rust") {
            Self::Rust
        } else if eq("c")
            || eq("h")
            || eq("cc")
            || eq("cpp")
            || eq("c++")
            || eq("cxx")
            || eq("hpp")
            || eq("hxx")
            || eq("hh")
            || eq("ino")
        {
            Self::Cpp
        } else if eq("js")
            || eq("mjs")
            || eq("cjs")
            || eq("jsx")
            || eq("ts")
            || eq("mts")
            || eq("cts")
            || eq("tsx")
            || eq("javascript")
            || eq("typescript")
        {
            Self::Js
        } else if eq("json") || eq("jsonc") || eq("json5") {
            Self::Json
        } else if eq("toml") {
            Self::Toml
        } else if eq("yaml") || eq("yml") {
            Self::Yaml
        } else if eq("sql") || eq("sqlite") || eq("postgres") || eq("pgsql") {
            Self::Sql
        } else if eq("sh")
            || eq("bash")
            || eq("zsh")
            || eq("fish")
            || eq("shell")
            || eq("pwsh")
            || eq("ps1")
            || eq("powershell")
        {
            Self::Shell
        } else if eq("py") || eq("python") || eq("python3") || eq("pyi") {
            Self::Python
        } else if eq("html") || eq("htm") || eq("xml") || eq("svg") || eq("xhtml") {
            Self::Html
        } else if eq("css") || eq("scss") || eq("sass") || eq("less") {
            Self::Css
        } else if eq("md") || eq("markdown") {
            Self::Markdown
        } else {
            Self::Plain
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightToken {
    Plain,
    Comment,
    Keyword,
    String,
    Number,
    TypeName,
    Function,
    MacroAttr,
    Operator,
    Punctuation,
}

impl SyntaxPalette {
    pub fn color_for(&self, token: HighlightToken, text_primary: Rgba) -> Rgba {
        match token {
            HighlightToken::Plain => text_primary,
            HighlightToken::Comment => self.comment,
            HighlightToken::Keyword => self.keyword,
            HighlightToken::String => self.string,
            HighlightToken::Number => self.number,
            HighlightToken::TypeName => self.type_name,
            HighlightToken::Function => self.function,
            HighlightToken::MacroAttr => self.macro_attr,
            HighlightToken::Operator => self.operator,
            HighlightToken::Punctuation => self.punctuation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LexState {
    #[default]
    Normal,
    BlockComment {
        depth: u32,
    },
    HtmlComment,
    RawString {
        hashes: u8,
    },
    DoubleString,
    SingleString,
    TripleDouble,
    TripleSingle,
    TemplateLiteral,
    MdFence {
        ch: u8,
        len: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenSpan {
    pub start: usize,
    pub end: usize,
    pub token: HighlightToken,
}

#[derive(Default)]
struct CacheEntry {
    lang: Option<SyntaxLang>,
    in_state: LexState,
    out_state: LexState,
    text: String,
    spans: Arc<[TokenSpan]>,
}

#[derive(Default)]
pub struct HighlightCache {
    entries: Vec<CacheEntry>,
}

impl HighlightCache {
    pub fn get_or_compute(
        &mut self,
        block_idx: usize,
        lang: SyntaxLang,
        text: &str,
        in_state: LexState,
    ) -> (Arc<[TokenSpan]>, LexState) {
        if self.entries.len() <= block_idx {
            self.entries.resize_with(block_idx + 1, CacheEntry::default);
        }
        let entry = &mut self.entries[block_idx];
        if entry.lang == Some(lang) && entry.in_state == in_state && entry.text == text {
            return (entry.spans.clone(), entry.out_state);
        }
        let (spans, out_state) = highlight_line(lang, text, in_state);
        let arc: Arc<[TokenSpan]> = Arc::from(spans);
        entry.lang = Some(lang);
        entry.in_state = in_state;
        entry.out_state = out_state;
        entry.text.clear();
        entry.text.push_str(text);
        entry.spans = arc.clone();
        (arc, out_state)
    }

    pub fn truncate(&mut self, len: usize) {
        if self.entries.len() > len {
            self.entries.truncate(len);
        }
    }
}

struct Emitter {
    spans: Vec<TokenSpan>,
}

impl Emitter {
    fn new(cap: usize) -> Self {
        Self {
            spans: Vec::with_capacity(cap),
        }
    }

    #[inline]
    fn push(&mut self, start: usize, end: usize, token: HighlightToken) {
        if start >= end {
            return;
        }
        if let Some(last) = self.spans.last_mut()
            && last.end == start
            && last.token == token
        {
            last.end = end;
            return;
        }
        self.spans.push(TokenSpan { start, end, token });
    }
}

pub fn highlight_line(
    lang: SyntaxLang,
    line: &str,
    in_state: LexState,
) -> (Vec<TokenSpan>, LexState) {
    if line.is_empty() {
        return (Vec::new(), in_state);
    }
    if lang == SyntaxLang::Plain {
        return (
            vec![TokenSpan {
                start: 0,
                end: line.len(),
                token: HighlightToken::Plain,
            }],
            LexState::Normal,
        );
    }

    match lang {
        SyntaxLang::Plain => unreachable!(),
        SyntaxLang::Rust => lex_c_like(line, in_state, CStyle::Rust),
        SyntaxLang::Cpp => lex_c_like(line, in_state, CStyle::Cpp),
        SyntaxLang::Js => lex_c_like(line, in_state, CStyle::Js),
        SyntaxLang::Json => lex_c_like(line, in_state, CStyle::Json),
        SyntaxLang::Css => lex_c_like(line, in_state, CStyle::Css),
        SyntaxLang::Python => lex_python(line, in_state),
        SyntaxLang::Toml => lex_toml(line, in_state),
        SyntaxLang::Yaml => lex_yaml(line),
        SyntaxLang::Sql => lex_sql(line, in_state),
        SyntaxLang::Shell => lex_shell(line, in_state),
        SyntaxLang::Html => lex_html(line, in_state),
        SyntaxLang::Markdown => lex_markdown(line, in_state),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CStyle {
    Rust,
    Cpp,
    Js,
    Json,
    Css,
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

#[inline]
fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn advance_utf8(bytes: &[u8], i: usize) -> usize {
    let b = bytes[i];
    if b < 0x80 {
        i + 1
    } else if b < 0xE0 {
        (i + 2).min(bytes.len())
    } else if b < 0xF0 {
        (i + 3).min(bytes.len())
    } else {
        (i + 4).min(bytes.len())
    }
}

/// Scans a single- or double-quoted literal starting at `i` (after the opening quote).
/// Returns `(end_index_after_close_or_eol, closed)`.
fn scan_quoted(
    bytes: &[u8],
    mut i: usize,
    quote: u8,
    allow_backslash_escape: bool,
) -> (usize, bool) {
    while i < bytes.len() {
        let b = bytes[i];
        if allow_backslash_escape && b == b'\\' {
            i += 1;
            if i < bytes.len() {
                i = advance_utf8(bytes, i);
            }
            continue;
        }
        if b == quote {
            return (i + 1, true);
        }
        i = advance_utf8(bytes, i);
    }
    (i, false)
}

/// Scans a triple-quoted string body starting at `i`.
/// Returns `(end_index_after_close_or_eol, closed)`.
fn scan_triple(bytes: &[u8], mut i: usize, quote: u8, allow_escape: bool) -> (usize, bool) {
    while i < bytes.len() {
        let b = bytes[i];
        if allow_escape && b == b'\\' {
            i += 1;
            if i < bytes.len() {
                i = advance_utf8(bytes, i);
            }
            continue;
        }
        if b == quote && i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote {
            return (i + 3, true);
        }
        i = advance_utf8(bytes, i);
    }
    (i, false)
}

/// Scans a Rust raw string body (`"` followed by `hashes` `#` bytes).
fn scan_raw_string(bytes: &[u8], mut i: usize, hashes: u8) -> (usize, bool) {
    let need = hashes as usize;
    while i < bytes.len() {
        if bytes[i] == b'"' && i + need < bytes.len() {
            let mut ok = true;
            for k in 0..need {
                if bytes[i + 1 + k] != b'#' {
                    ok = false;
                    break;
                }
            }
            if ok {
                return (i + 1 + need, true);
            }
        }
        i = advance_utf8(bytes, i);
    }
    (i, false)
}

/// Scans a block comment (`/* ... */`), optionally supporting nested depth (Rust).
fn scan_block_comment(bytes: &[u8], mut i: usize, mut depth: u32, nested: bool) -> (usize, u32) {
    while i < bytes.len() {
        let b = bytes[i];
        if nested && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            depth = depth.saturating_add(1);
            i += 2;
            continue;
        }
        if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            depth = depth.saturating_sub(1);
            i += 2;
            if depth == 0 {
                return (i, 0);
            }
            continue;
        }
        i = advance_utf8(bytes, i);
    }
    (i, depth)
}

fn scan_number(bytes: &[u8], mut i: usize) -> usize {
    if bytes[i] == b'0' && i + 1 < bytes.len() {
        match bytes[i + 1] {
            b'x' | b'X' => {
                i += 2;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                return i;
            }
            b'b' | b'B' => {
                i += 2;
                while i < bytes.len() && matches!(bytes[i], b'0' | b'1' | b'_') {
                    i += 1;
                }
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                return i;
            }
            b'o' | b'O' => {
                i += 2;
                while i < bytes.len() && ((b'0'..=b'7').contains(&bytes[i]) || bytes[i] == b'_') {
                    i += 1;
                }
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                return i;
            }
            _ => {}
        }
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        if j < bytes.len() && bytes[j].is_ascii_digit() {
            i = j + 1;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        }
    }
    while i < bytes.len() && is_ident_cont(bytes[i]) {
        i += 1;
    }
    i
}

#[inline]
fn next_non_ws(bytes: &[u8], mut i: usize) -> Option<u8> {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    bytes.get(i).copied()
}

fn lex_c_like(line: &str, mut state: LexState, style: CStyle) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(16);
    let mut i = 0;

    // Handle active multiline state first.
    match state {
        LexState::BlockComment { depth } => {
            let (end, next_depth) =
                scan_block_comment(bytes, 0, depth.max(1), style == CStyle::Rust);
            em.push(0, end, HighlightToken::Comment);
            i = end;
            state = if next_depth == 0 {
                LexState::Normal
            } else {
                LexState::BlockComment { depth: next_depth }
            };
        }
        LexState::RawString { hashes } => {
            let (end, closed) = scan_raw_string(bytes, 0, hashes);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        LexState::TemplateLiteral => {
            let (end, closed) = scan_quoted(bytes, 0, b'`', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        LexState::DoubleString => {
            let (end, closed) = scan_quoted(bytes, 0, b'"', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        LexState::SingleString => {
            let (end, closed) = scan_quoted(bytes, 0, b'\'', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        _ => state = LexState::Normal,
    }

    while i < bytes.len() {
        let b = bytes[i];

        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            em.push(start, i, HighlightToken::Plain);
            continue;
        }

        // Line comments
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            em.push(i, bytes.len(), HighlightToken::Comment);
            return (em.spans, state);
        }

        // Block comments
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let (end, next_depth) = scan_block_comment(bytes, i + 2, 1, style == CStyle::Rust);
            em.push(i, end, HighlightToken::Comment);
            i = end;
            if next_depth > 0 {
                state = LexState::BlockComment { depth: next_depth };
            }
            continue;
        }

        // Rust attributes (#[...], #![...]) and C/C++ preprocessor (#include, #define, ...)
        if b == b'#' {
            if style == CStyle::Cpp {
                let start = i;
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                em.push(start, i, HighlightToken::MacroAttr);
                continue;
            }
            if style == CStyle::Rust
                && i + 1 < bytes.len()
                && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!')
            {
                let start = i;
                i += if bytes[i + 1] == b'!' { 2 } else { 1 };
                if i < bytes.len() && bytes[i] == b'[' {
                    let mut depth = 1usize;
                    i += 1;
                    while i < bytes.len() && depth > 0 {
                        match bytes[i] {
                            b'[' => {
                                depth += 1;
                                i += 1;
                            }
                            b']' => {
                                depth -= 1;
                                i += 1;
                            }
                            b'"' => {
                                let (end, _) = scan_quoted(bytes, i + 1, b'"', true);
                                i = end;
                            }
                            _ => i = advance_utf8(bytes, i),
                        }
                    }
                }
                em.push(start, i, HighlightToken::MacroAttr);
                continue;
            }
            if style == CStyle::Css {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit()) {
                    i += 1;
                }
                em.push(
                    start,
                    i,
                    if i > start + 1 {
                        HighlightToken::Number
                    } else {
                        HighlightToken::Punctuation
                    },
                );
                continue;
            }
        }

        // CSS @-rules
        if style == CStyle::Css && b == b'@' {
            let start = i;
            i += 1;
            while i < bytes.len() && (is_ident_cont(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            em.push(start, i, HighlightToken::MacroAttr);
            continue;
        }

        // Rust raw strings: r#"..."#, br#"..."#, cr#"..."#
        if style == CStyle::Rust
            && let Some((prefix_len, hashes)) = match_rust_raw_string(&bytes[i..])
        {
            let (end, closed) = scan_raw_string(bytes, i + prefix_len, hashes);
            em.push(i, end, HighlightToken::String);
            i = end;
            if !closed {
                state = LexState::RawString { hashes };
            }
            continue;
        }

        // Double-quoted strings
        if b == b'"' {
            let (end, closed) = scan_quoted(bytes, i + 1, b'"', true);
            let tok = if style == CStyle::Json && next_non_ws(bytes, end) == Some(b':') {
                HighlightToken::TypeName
            } else {
                HighlightToken::String
            };
            em.push(i, end, tok);
            i = end;
            if !closed && matches!(style, CStyle::Rust | CStyle::Cpp | CStyle::Css) {
                state = LexState::DoubleString;
            }
            continue;
        }

        // Single-quoted strings / char literals / Rust lifetimes
        if b == b'\'' {
            if style == CStyle::Rust {
                if i + 1 < bytes.len() && is_ident_start(bytes[i + 1]) {
                    let mut j = i + 2;
                    while j < bytes.len() && is_ident_cont(bytes[j]) {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&b'\'') {
                        em.push(i, j + 1, HighlightToken::String);
                        i = j + 1;
                    } else {
                        em.push(i, j, HighlightToken::TypeName);
                        i = j;
                    }
                    continue;
                }
                let (end, _) = scan_quoted(bytes, i + 1, b'\'', true);
                em.push(i, end, HighlightToken::String);
                i = end;
                continue;
            }
            let (end, closed) = scan_quoted(bytes, i + 1, b'\'', true);
            em.push(i, end, HighlightToken::String);
            i = end;
            if !closed && matches!(style, CStyle::Cpp | CStyle::Css) {
                state = LexState::SingleString;
            }
            continue;
        }

        // JS/TS template literals
        if style == CStyle::Js && b == b'`' {
            let (end, closed) = scan_quoted(bytes, i + 1, b'`', true);
            em.push(i, end, HighlightToken::String);
            i = end;
            if !closed {
                state = LexState::TemplateLiteral;
            }
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let end = scan_number(bytes, i);
            em.push(i, end, HighlightToken::Number);
            i = end;
            continue;
        }

        // Identifiers / keywords / types / functions / macros
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (is_ident_cont(bytes[i]) || (style == CStyle::Css && bytes[i] == b'-'))
            {
                i += 1;
            }
            let word = &line[start..i];
            let next = next_non_ws(bytes, i);
            let tok = if is_keyword(style, word) {
                HighlightToken::Keyword
            } else if style == CStyle::Rust
                && bytes.get(i) == Some(&b'!')
                && bytes.get(i + 1) != Some(&b'=')
            {
                i += 1;
                HighlightToken::MacroAttr
            } else if is_builtin_type(style, word) {
                HighlightToken::TypeName
            } else if next == Some(b'(') && style != CStyle::Json {
                HighlightToken::Function
            } else if word.as_bytes()[0].is_ascii_uppercase() && style != CStyle::Json {
                HighlightToken::TypeName
            } else {
                HighlightToken::Plain
            };
            em.push(start, i, tok);
            continue;
        }

        // JS/TS decorators
        if style == CStyle::Js && b == b'@' {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            em.push(start, i, HighlightToken::MacroAttr);
            continue;
        }

        // Operators vs punctuation
        if b < 0x80 {
            let tok = if matches!(
                b,
                b'+' | b'-'
                    | b'*'
                    | b'/'
                    | b'%'
                    | b'='
                    | b'!'
                    | b'<'
                    | b'>'
                    | b'&'
                    | b'|'
                    | b'^'
                    | b'~'
                    | b'?'
                    | b':'
            ) {
                HighlightToken::Operator
            } else if matches!(
                b,
                b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'.'
            ) {
                HighlightToken::Punctuation
            } else {
                HighlightToken::Plain
            };
            em.push(i, i + 1, tok);
            i += 1;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }

    (em.spans, state)
}

fn match_rust_raw_string(bytes: &[u8]) -> Option<(usize, u8)> {
    let mut i = 0;
    if bytes.first() == Some(&b'b') || bytes.first() == Some(&b'c') {
        i = 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    i += 1;
    let mut hashes = 0u8;
    while bytes.get(i) == Some(&b'#') {
        if hashes == u8::MAX {
            return None;
        }
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) == Some(&b'"') {
        Some((i + 1, hashes))
    } else {
        None
    }
}

fn is_keyword(style: CStyle, w: &str) -> bool {
    match style {
        CStyle::Rust => matches!(
            w,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        CStyle::Cpp => matches!(
            w,
            "alignas"
                | "alignof"
                | "auto"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "constexpr"
                | "consteval"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "explicit"
                | "export"
                | "extern"
                | "false"
                | "for"
                | "friend"
                | "goto"
                | "if"
                | "inline"
                | "mutable"
                | "namespace"
                | "new"
                | "noexcept"
                | "nullptr"
                | "operator"
                | "override"
                | "private"
                | "protected"
                | "public"
                | "register"
                | "return"
                | "sizeof"
                | "static"
                | "static_assert"
                | "struct"
                | "switch"
                | "template"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "typedef"
                | "typename"
                | "union"
                | "using"
                | "virtual"
                | "volatile"
                | "while"
        ),
        CStyle::Js => matches!(
            w,
            "as" | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "debugger"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "of"
                | "package"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "undefined"
                | "var"
                | "void"
                | "while"
                | "with"
                | "yield"
        ),
        CStyle::Json => matches!(w, "true" | "false" | "null"),
        CStyle::Css => matches!(
            w,
            "important"
                | "inherit"
                | "initial"
                | "unset"
                | "none"
                | "auto"
                | "solid"
                | "flex"
                | "grid"
                | "block"
                | "inline"
                | "absolute"
                | "relative"
                | "fixed"
                | "sticky"
        ),
    }
}

fn is_builtin_type(style: CStyle, w: &str) -> bool {
    match style {
        CStyle::Rust => matches!(
            w,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "Self"
        ),
        CStyle::Cpp => matches!(
            w,
            "bool"
                | "char"
                | "char8_t"
                | "char16_t"
                | "char32_t"
                | "wchar_t"
                | "short"
                | "int"
                | "long"
                | "signed"
                | "unsigned"
                | "float"
                | "double"
                | "void"
                | "size_t"
                | "ssize_t"
                | "int8_t"
                | "int16_t"
                | "int32_t"
                | "int64_t"
                | "uint8_t"
                | "uint16_t"
                | "uint32_t"
                | "uint64_t"
                | "std"
                | "string"
                | "string_view"
                | "vector"
        ),
        CStyle::Js => matches!(
            w,
            "any"
                | "bigint"
                | "boolean"
                | "never"
                | "number"
                | "object"
                | "string"
                | "symbol"
                | "unknown"
                | "void"
        ),
        CStyle::Json | CStyle::Css => false,
    }
}

fn lex_python(line: &str, mut state: LexState) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(16);
    let mut i = 0;

    match state {
        LexState::TripleDouble => {
            let (end, closed) = scan_triple(bytes, 0, b'"', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        LexState::TripleSingle => {
            let (end, closed) = scan_triple(bytes, 0, b'\'', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        _ => state = LexState::Normal,
    }

    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            em.push(start, i, HighlightToken::Plain);
            continue;
        }
        if b == b'#' {
            em.push(i, bytes.len(), HighlightToken::Comment);
            return (em.spans, state);
        }
        if b == b'@' {
            let start = i;
            i += 1;
            while i < bytes.len() && (is_ident_cont(bytes[i]) || bytes[i] == b'.') {
                i += 1;
            }
            em.push(start, i, HighlightToken::MacroAttr);
            continue;
        }
        if b == b'"' || b == b'\'' {
            if i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b {
                let (end, closed) = scan_triple(bytes, i + 3, b, true);
                em.push(i, end, HighlightToken::String);
                i = end;
                if !closed {
                    state = if b == b'"' {
                        LexState::TripleDouble
                    } else {
                        LexState::TripleSingle
                    };
                }
                continue;
            }
            let (end, _) = scan_quoted(bytes, i + 1, b, true);
            em.push(i, end, HighlightToken::String);
            i = end;
            continue;
        }
        if b.is_ascii_digit() {
            let end = scan_number(bytes, i);
            em.push(i, end, HighlightToken::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &line[start..i];
            let tok = if matches!(
                word,
                "False"
                    | "None"
                    | "True"
                    | "and"
                    | "as"
                    | "assert"
                    | "async"
                    | "await"
                    | "break"
                    | "class"
                    | "continue"
                    | "def"
                    | "del"
                    | "elif"
                    | "else"
                    | "except"
                    | "finally"
                    | "for"
                    | "from"
                    | "global"
                    | "if"
                    | "import"
                    | "in"
                    | "is"
                    | "lambda"
                    | "nonlocal"
                    | "not"
                    | "or"
                    | "pass"
                    | "raise"
                    | "return"
                    | "try"
                    | "while"
                    | "with"
                    | "yield"
                    | "match"
                    | "case"
            ) {
                HighlightToken::Keyword
            } else if matches!(
                word,
                "int"
                    | "float"
                    | "str"
                    | "bool"
                    | "list"
                    | "dict"
                    | "tuple"
                    | "set"
                    | "bytes"
                    | "object"
            ) {
                HighlightToken::TypeName
            } else if next_non_ws(bytes, i) == Some(b'(') {
                HighlightToken::Function
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                HighlightToken::TypeName
            } else {
                HighlightToken::Plain
            };
            em.push(start, i, tok);
            continue;
        }
        if b < 0x80 {
            let tok = if matches!(
                b,
                b'+' | b'-'
                    | b'*'
                    | b'/'
                    | b'%'
                    | b'='
                    | b'!'
                    | b'<'
                    | b'>'
                    | b'&'
                    | b'|'
                    | b'^'
                    | b'~'
                    | b':'
            ) {
                HighlightToken::Operator
            } else if matches!(
                b,
                b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'.'
            ) {
                HighlightToken::Punctuation
            } else {
                HighlightToken::Plain
            };
            em.push(i, i + 1, tok);
            i += 1;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, state)
}

fn lex_toml(line: &str, mut state: LexState) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(12);
    let mut i = 0;

    match state {
        LexState::TripleDouble => {
            let (end, closed) = scan_triple(bytes, 0, b'"', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        LexState::TripleSingle => {
            let (end, closed) = scan_triple(bytes, 0, b'\'', false);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        _ => state = LexState::Normal,
    }

    let trimmed_start = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(bytes.len());
    if i == 0 && trimmed_start < bytes.len() && bytes[trimmed_start] == b'[' {
        em.push(0, trimmed_start, HighlightToken::Plain);
        em.push(trimmed_start, bytes.len(), HighlightToken::TypeName);
        return (em.spans, state);
    }

    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            em.push(start, i, HighlightToken::Plain);
            continue;
        }
        if b == b'#' {
            em.push(i, bytes.len(), HighlightToken::Comment);
            return (em.spans, state);
        }
        if b == b'"' || b == b'\'' {
            if i + 2 < bytes.len() && bytes[i + 1] == b && bytes[i + 2] == b {
                let (end, closed) = scan_triple(bytes, i + 3, b, b == b'"');
                em.push(i, end, HighlightToken::String);
                i = end;
                if !closed {
                    state = if b == b'"' {
                        LexState::TripleDouble
                    } else {
                        LexState::TripleSingle
                    };
                }
                continue;
            }
            let (end, _) = scan_quoted(bytes, i + 1, b, b == b'"');
            em.push(i, end, HighlightToken::String);
            i = end;
            continue;
        }
        if b.is_ascii_digit() {
            let end = scan_number(bytes, i);
            em.push(i, end, HighlightToken::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && (is_ident_cont(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            let word = &line[start..i];
            let tok = if matches!(word, "true" | "false") {
                HighlightToken::Keyword
            } else if next_non_ws(bytes, i) == Some(b'=') {
                HighlightToken::TypeName
            } else {
                HighlightToken::Plain
            };
            em.push(start, i, tok);
            continue;
        }
        if b < 0x80 {
            let tok = if b == b'=' {
                HighlightToken::Operator
            } else if matches!(b, b'[' | b']' | b'{' | b'}' | b',' | b'.') {
                HighlightToken::Punctuation
            } else {
                HighlightToken::Plain
            };
            em.push(i, i + 1, tok);
            i += 1;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, state)
}

fn lex_yaml(line: &str) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(12);
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            em.push(start, i, HighlightToken::Plain);
            continue;
        }
        if b == b'#' {
            em.push(i, bytes.len(), HighlightToken::Comment);
            return (em.spans, LexState::Normal);
        }
        if b == b'"' || b == b'\'' {
            let (end, _) = scan_quoted(bytes, i + 1, b, b == b'"');
            em.push(i, end, HighlightToken::String);
            i = end;
            continue;
        }
        if b.is_ascii_digit() {
            let end = scan_number(bytes, i);
            em.push(i, end, HighlightToken::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && (is_ident_cont(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            let word = &line[start..i];
            let tok = if bytes.get(i) == Some(&b':') {
                HighlightToken::TypeName
            } else if matches!(word, "true" | "false" | "null" | "yes" | "no") {
                HighlightToken::Keyword
            } else {
                HighlightToken::Plain
            };
            em.push(start, i, tok);
            continue;
        }
        if b < 0x80 {
            let tok = if matches!(b, b':' | b'-' | b'|' | b'>') {
                HighlightToken::Operator
            } else if matches!(b, b'[' | b']' | b'{' | b'}' | b',') {
                HighlightToken::Punctuation
            } else {
                HighlightToken::Plain
            };
            em.push(i, i + 1, tok);
            i += 1;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, LexState::Normal)
}

fn is_sql_keyword(w: &str) -> bool {
    const KWS: &[&str] = &[
        "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create",
        "table", "index", "drop", "alter", "join", "inner", "left", "right", "outer", "on", "and",
        "or", "not", "null", "is", "in", "as", "order", "by", "group", "having", "limit", "offset",
        "distinct", "union", "all", "primary", "key", "unique", "default", "begin", "commit",
        "rollback", "true", "false", "case", "when", "then", "else", "end", "with",
    ];
    KWS.iter().any(|kw| w.eq_ignore_ascii_case(kw))
}

fn is_sql_type(w: &str) -> bool {
    const TYPES: &[&str] = &[
        "int",
        "integer",
        "bigint",
        "text",
        "varchar",
        "boolean",
        "real",
        "float",
        "blob",
        "date",
        "timestamp",
        "uuid",
    ];
    TYPES.iter().any(|t| w.eq_ignore_ascii_case(t))
}

fn is_shell_keyword(w: &str) -> bool {
    const KWS: &[&str] = &[
        "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
        "esac", "function", "return", "exit", "export", "local", "set", "unset", "param",
        "foreach", "switch", "try", "catch", "finally", "true", "false",
    ];
    KWS.iter().any(|kw| w.eq_ignore_ascii_case(kw))
}

fn lex_sql(line: &str, mut state: LexState) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(16);
    let mut i = 0;

    match state {
        LexState::BlockComment { depth } => {
            let (end, next_depth) = scan_block_comment(bytes, 0, depth.max(1), false);
            em.push(0, end, HighlightToken::Comment);
            i = end;
            state = if next_depth == 0 {
                LexState::Normal
            } else {
                LexState::BlockComment { depth: next_depth }
            };
        }
        LexState::SingleString => {
            let (end, closed) = scan_quoted(bytes, 0, b'\'', false);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        _ => state = LexState::Normal,
    }

    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            em.push(start, i, HighlightToken::Plain);
            continue;
        }
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            em.push(i, bytes.len(), HighlightToken::Comment);
            return (em.spans, state);
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let (end, next_depth) = scan_block_comment(bytes, i + 2, 1, false);
            em.push(i, end, HighlightToken::Comment);
            i = end;
            if next_depth > 0 {
                state = LexState::BlockComment { depth: next_depth };
            }
            continue;
        }
        if b == b'\'' {
            let (end, closed) = scan_quoted(bytes, i + 1, b'\'', false);
            em.push(i, end, HighlightToken::String);
            i = end;
            if !closed {
                state = LexState::SingleString;
            }
            continue;
        }
        if b.is_ascii_digit() {
            let end = scan_number(bytes, i);
            em.push(i, end, HighlightToken::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &line[start..i];
            let tok = if is_sql_keyword(word) {
                HighlightToken::Keyword
            } else if is_sql_type(word) {
                HighlightToken::TypeName
            } else if next_non_ws(bytes, i) == Some(b'(') {
                HighlightToken::Function
            } else {
                HighlightToken::Plain
            };
            em.push(start, i, tok);
            continue;
        }
        if b < 0x80 {
            let tok = if matches!(
                b,
                b'=' | b'<' | b'>' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%'
            ) {
                HighlightToken::Operator
            } else if matches!(b, b'(' | b')' | b',' | b';' | b'.') {
                HighlightToken::Punctuation
            } else {
                HighlightToken::Plain
            };
            em.push(i, i + 1, tok);
            i += 1;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, state)
}

fn lex_shell(line: &str, mut state: LexState) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(16);
    let mut i = 0;

    match state {
        LexState::DoubleString => {
            let (end, closed) = scan_quoted(bytes, 0, b'"', true);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        LexState::SingleString => {
            let (end, closed) = scan_quoted(bytes, 0, b'\'', false);
            em.push(0, end, HighlightToken::String);
            i = end;
            if closed {
                state = LexState::Normal;
            }
        }
        _ => state = LexState::Normal,
    }

    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
            em.push(start, i, HighlightToken::Plain);
            continue;
        }
        if b == b'#' {
            em.push(i, bytes.len(), HighlightToken::Comment);
            return (em.spans, state);
        }
        if b == b'"' {
            let (end, closed) = scan_quoted(bytes, i + 1, b'"', true);
            em.push(i, end, HighlightToken::String);
            i = end;
            if !closed {
                state = LexState::DoubleString;
            }
            continue;
        }
        if b == b'\'' {
            let (end, closed) = scan_quoted(bytes, i + 1, b'\'', false);
            em.push(i, end, HighlightToken::String);
            i = end;
            if !closed {
                state = LexState::SingleString;
            }
            continue;
        }
        if b == b'$' {
            let start = i;
            i += 1;
            if i < bytes.len() && bytes[i] == b'{' {
                i += 1;
                while i < bytes.len() && bytes[i] != b'}' {
                    i = advance_utf8(bytes, i);
                }
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                while i < bytes.len() && (is_ident_cont(bytes[i]) || bytes[i] == b':') {
                    i += 1;
                }
            }
            em.push(start, i, HighlightToken::MacroAttr);
            continue;
        }
        if b.is_ascii_digit() {
            let end = scan_number(bytes, i);
            em.push(i, end, HighlightToken::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && (is_ident_cont(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            let word = &line[start..i];
            let tok = if is_shell_keyword(word) {
                HighlightToken::Keyword
            } else {
                HighlightToken::Plain
            };
            em.push(start, i, tok);
            continue;
        }
        if b < 0x80 {
            let tok = if matches!(b, b'|' | b'&' | b'>' | b'<' | b'=' | b'!') {
                HighlightToken::Operator
            } else if matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}' | b';' | b',') {
                HighlightToken::Punctuation
            } else {
                HighlightToken::Plain
            };
            em.push(i, i + 1, tok);
            i += 1;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, state)
}

fn lex_html(line: &str, mut state: LexState) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    let mut em = Emitter::new(16);
    let mut i = 0;

    if state == LexState::HtmlComment {
        if let Some(pos) = line.find("-->") {
            let end = pos + 3;
            em.push(0, end, HighlightToken::Comment);
            i = end;
            state = LexState::Normal;
        } else {
            em.push(0, bytes.len(), HighlightToken::Comment);
            return (em.spans, LexState::HtmlComment);
        }
    }

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if line[i..].starts_with("<!--") {
                if let Some(rel) = line[i + 4..].find("-->") {
                    let end = i + 4 + rel + 3;
                    em.push(i, end, HighlightToken::Comment);
                    i = end;
                } else {
                    em.push(i, bytes.len(), HighlightToken::Comment);
                    return (em.spans, LexState::HtmlComment);
                }
                continue;
            }
            em.push(i, i + 1, HighlightToken::Punctuation);
            i += 1;
            if i < bytes.len() && (bytes[i] == b'/' || bytes[i] == b'!') {
                em.push(i, i + 1, HighlightToken::Punctuation);
                i += 1;
            }
            let tag_start = i;
            while i < bytes.len()
                && (is_ident_cont(bytes[i]) || bytes[i] == b'-' || bytes[i] == b':')
            {
                i += 1;
            }
            em.push(tag_start, i, HighlightToken::Keyword);
            while i < bytes.len() && bytes[i] != b'>' {
                let b = bytes[i];
                if b == b'"' || b == b'\'' {
                    let (end, _) = scan_quoted(bytes, i + 1, b, false);
                    em.push(i, end, HighlightToken::String);
                    i = end;
                } else if is_ident_start(b) {
                    let s = i;
                    i += 1;
                    while i < bytes.len()
                        && (is_ident_cont(bytes[i]) || bytes[i] == b'-' || bytes[i] == b':')
                    {
                        i += 1;
                    }
                    em.push(s, i, HighlightToken::TypeName);
                } else if b == b'=' {
                    em.push(i, i + 1, HighlightToken::Operator);
                    i += 1;
                } else if b == b'/' {
                    em.push(i, i + 1, HighlightToken::Punctuation);
                    i += 1;
                } else {
                    let next = advance_utf8(bytes, i);
                    em.push(i, next, HighlightToken::Plain);
                    i = next;
                }
            }
            if i < bytes.len() && bytes[i] == b'>' {
                em.push(i, i + 1, HighlightToken::Punctuation);
                i += 1;
            }
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, state)
}

fn lex_markdown(line: &str, state: LexState) -> (Vec<TokenSpan>, LexState) {
    let bytes = line.as_bytes();
    if let LexState::MdFence { ch, len } = state {
        let trimmed = line.trim();
        let tb = trimmed.as_bytes();
        let count = tb.iter().take_while(|&&b| b == ch).count();
        if count >= len as usize && count == tb.len() {
            return (
                vec![TokenSpan {
                    start: 0,
                    end: line.len(),
                    token: HighlightToken::Comment,
                }],
                LexState::Normal,
            );
        }
        return (
            vec![TokenSpan {
                start: 0,
                end: line.len(),
                token: HighlightToken::String,
            }],
            state,
        );
    }

    if let Some(first) = bytes.first().copied()
        && (first == b'`' || first == b'~')
    {
        let run = bytes.iter().take_while(|&&b| b == first).count();
        if run >= 3 {
            let next_len = run.min(u8::MAX as usize) as u8;
            return (
                vec![TokenSpan {
                    start: 0,
                    end: line.len(),
                    token: HighlightToken::Comment,
                }],
                LexState::MdFence {
                    ch: first,
                    len: next_len,
                },
            );
        }
    }

    if bytes.first() == Some(&b'#') {
        return (
            vec![TokenSpan {
                start: 0,
                end: line.len(),
                token: HighlightToken::Keyword,
            }],
            LexState::Normal,
        );
    }
    if bytes.first() == Some(&b'>') {
        return (
            vec![TokenSpan {
                start: 0,
                end: line.len(),
                token: HighlightToken::Comment,
            }],
            LexState::Normal,
        );
    }

    let mut em = Emitter::new(8);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let (end, _) = scan_quoted(bytes, i + 1, b'`', false);
            em.push(i, end, HighlightToken::String);
            i = end;
        } else {
            let next = advance_utf8(bytes, i);
            em.push(i, next, HighlightToken::Plain);
            i = next;
        }
    }
    (em.spans, LexState::Normal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn assert_valid_spans(line: &str, spans: &[TokenSpan]) {
        if line.is_empty() {
            assert!(spans.is_empty());
            return;
        }
        let mut cursor = 0;
        for s in spans {
            assert!(s.start < s.end, "empty span in {line:?}: {s:?}");
            assert_eq!(s.start, cursor, "gap/overlap in {line:?}: {spans:?}");
            assert!(s.end <= line.len());
            assert!(line.is_char_boundary(s.start), "start not char boundary");
            assert!(line.is_char_boundary(s.end), "end not char boundary");
            cursor = s.end;
        }
        assert_eq!(cursor, line.len(), "incomplete coverage in {line:?}");
    }

    #[test]
    fn cross_line_rust_nested_block_comments_and_raw_strings() {
        let l1 = "/* outer /* inner";
        let (s1, st1) = highlight_line(SyntaxLang::Rust, l1, LexState::Normal);
        assert_valid_spans(l1, &s1);
        assert_eq!(st1, LexState::BlockComment { depth: 2 });

        let l2 = "still comment */ still outer";
        let (s2, st2) = highlight_line(SyntaxLang::Rust, l2, st1);
        assert_valid_spans(l2, &s2);
        assert_eq!(st2, LexState::BlockComment { depth: 1 });
        assert_eq!(s2[0].token, HighlightToken::Comment);

        let l3 = "*/ let x = 1;";
        let (s3, st3) = highlight_line(SyntaxLang::Rust, l3, st2);
        assert_valid_spans(l3, &s3);
        assert_eq!(st3, LexState::Normal);
        assert_eq!(s3[0].token, HighlightToken::Comment);
        assert!(
            s3.iter()
                .any(|sp| sp.token == HighlightToken::Keyword && &l3[sp.start..sp.end] == "let")
        );

        let r1 = "let s = r#\"line one";
        let (sr1, str1) = highlight_line(SyntaxLang::Rust, r1, LexState::Normal);
        assert_valid_spans(r1, &sr1);
        assert_eq!(str1, LexState::RawString { hashes: 1 });

        let r2 = "line two \"#; let y = 2;";
        let (sr2, str2) = highlight_line(SyntaxLang::Rust, r2, str1);
        assert_valid_spans(r2, &sr2);
        assert_eq!(str2, LexState::Normal);
        assert_eq!(sr2[0].token, HighlightToken::String);
        assert!(
            sr2.iter()
                .any(|sp| sp.token == HighlightToken::Number && &r2[sp.start..sp.end] == "2")
        );
    }

    #[test]
    fn cross_line_python_triple_quotes_and_js_template_literals() {
        let (p1, st) = highlight_line(SyntaxLang::Python, "doc = \"\"\"hello", LexState::Normal);
        assert_valid_spans("doc = \"\"\"hello", &p1);
        assert_eq!(st, LexState::TripleDouble);
        let (p2, st) = highlight_line(SyntaxLang::Python, "world\"\"\" # tail", st);
        assert_valid_spans("world\"\"\" # tail", &p2);
        assert_eq!(st, LexState::Normal);
        assert_eq!(p2[0].token, HighlightToken::String);
        assert!(p2.iter().any(|sp| sp.token == HighlightToken::Comment));

        let (j1, jst) = highlight_line(SyntaxLang::Js, "const s = `a", LexState::Normal);
        assert_valid_spans("const s = `a", &j1);
        assert_eq!(jst, LexState::TemplateLiteral);
        let (j2, jst) = highlight_line(SyntaxLang::Js, "b`; return 42;", jst);
        assert_valid_spans("b`; return 42;", &j2);
        assert_eq!(jst, LexState::Normal);
        assert_eq!(j2[0].token, HighlightToken::String);
    }

    #[test]
    fn rust_neq_does_not_trigger_macro_highlight() {
        let line = "if foo != bar { }";
        let (spans, _) = highlight_line(SyntaxLang::Rust, line, LexState::Normal);
        assert_valid_spans(line, &spans);
        assert!(!spans.iter().any(|sp| sp.token == HighlightToken::MacroAttr));
    }

    #[test]
    fn cpp_sample_from_live_wal_highlights_cleanly() {
        let lines = ["int main() {", "  std::printf(\"Hello world\");", "}"];
        let mut st = LexState::Normal;
        for line in lines {
            let (spans, next) = highlight_line(SyntaxLang::Cpp, line, st);
            assert_valid_spans(line, &spans);
            st = next;
        }
        assert_eq!(st, LexState::Normal);
        let (s1, _) = highlight_line(SyntaxLang::Cpp, lines[1], LexState::Normal);
        assert!(
            s1.iter().any(|sp| sp.token == HighlightToken::Function
                && &lines[1][sp.start..sp.end] == "printf")
        );
        assert!(s1.iter().any(|sp| sp.token == HighlightToken::String
            && &lines[1][sp.start..sp.end] == "\"Hello world\""));
    }

    #[test]
    fn cache_reuses_arc_on_unchanged_input_and_invalidates_on_state_change() {
        let mut cache = HighlightCache::default();
        let (a, st1) = cache.get_or_compute(0, SyntaxLang::Rust, "let x = 1;", LexState::Normal);
        let (b, st2) = cache.get_or_compute(0, SyntaxLang::Rust, "let x = 1;", LexState::Normal);
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(st1, st2);

        let (c, st3) = cache.get_or_compute(
            0,
            SyntaxLang::Rust,
            "let x = 1;",
            LexState::BlockComment { depth: 1 },
        );
        assert!(!Arc::ptr_eq(&a, &c));
        assert_eq!(st3, LexState::BlockComment { depth: 1 });
        assert_eq!(c[0].token, HighlightToken::Comment);
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 2048,
            .. ProptestConfig::default()
        })]

        #[test]
        fn fuzz_all_languages_never_panic_and_cover_exact_utf8_bytes(
            lang_tag in prop_oneof![
                Just(None::<String>),
                Just(Some("rust".to_owned())),
                Just(Some("cpp".to_owned())),
                Just(Some("ts".to_owned())),
                Just(Some("tsx".to_owned())),
                Just(Some("json".to_owned())),
                Just(Some("toml".to_owned())),
                Just(Some("yaml".to_owned())),
                Just(Some("sql".to_owned())),
                Just(Some("sh".to_owned())),
                Just(Some("pwsh".to_owned())),
                Just(Some("python".to_owned())),
                Just(Some("html".to_owned())),
                Just(Some("css".to_owned())),
                Just(Some("md".to_owned())),
                Just(Some("unknown_lang_🦀".to_owned())),
                any::<String>().prop_map(Some),
            ],
            text in ".*|[\\s\\S]{0,200}",
            state_ix in 0u8..10u8,
        ) {
            let lang = SyntaxLang::from_tag(lang_tag.as_deref());
            let in_state = match state_ix {
                0 => LexState::Normal,
                1 => LexState::BlockComment { depth: 1 },
                2 => LexState::BlockComment { depth: u32::MAX },
                3 => LexState::HtmlComment,
                4 => LexState::RawString { hashes: 3 },
                5 => LexState::DoubleString,
                6 => LexState::SingleString,
                7 => LexState::TripleDouble,
                8 => LexState::TripleSingle,
                _ => LexState::TemplateLiteral,
            };
            let (spans, _out_state) = highlight_line(lang, &text, in_state);
            assert_valid_spans(&text, &spans);
        }
    }
}
