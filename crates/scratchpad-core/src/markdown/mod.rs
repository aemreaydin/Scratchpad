mod parse_block;
mod parse_inline;
mod serialize;

pub use parse_block::{
    from_markdown, is_closing_code_fence, normalize_line_endings, parse_code_fence,
    parse_footnote_def_prefix, parse_numbered_prefix,
};
pub use serialize::{serialize_inline_with_footnotes, to_markdown, to_plain_text};
