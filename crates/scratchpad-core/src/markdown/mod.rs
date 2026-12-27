pub mod emoji;
pub(crate) mod parse_block;
mod parse_inline;
mod serialize;

pub use emoji::{MAX_EMOJI_SHORTCODE_BYTES, emoji_glyph, is_valid_emoji_shortcode_byte};
pub use parse_block::{
    from_markdown, is_closing_code_fence, normalize_line_endings, parse_code_fence,
    parse_footnote_def_prefix, parse_numbered_prefix,
};
pub(crate) use serialize::serialize_inline_with_atoms;
pub use serialize::{serialize_inline_with_footnotes, to_markdown, to_plain_text};
