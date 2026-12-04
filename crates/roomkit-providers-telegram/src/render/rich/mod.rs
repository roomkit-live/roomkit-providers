//! A text as Bot API 10.1 Rich Messages: telegramify-markdown's rich path
//! (`rich.py`), the one RoomKit's Python provider sends a text with when
//! its configuration asks for `rich_messages`: `telegramify_rich(text)`, in
//! its `html` mode.
//!
//! The text is read as the entity path reads it (`_parse`), footnotes on
//! and its LaTeX left as written; its walker writes Telegram Rich HTML block
//! by block; the blocks are put in messages of at most 32,768 bytes and
//! 500 blocks, a block past the bytes cut as valid Rich HTML first.
//!
//! Held to what telegramify-markdown gives, case by case
//! (`tests/fixtures/python_telegram_render_cases.json`: `rich`,
//! `rich_only`, `splits`). Python's two warnings (a paragraph split as its
//! plain text, a block sent alone past the limit) are not logged.

mod inline;
mod split;
mod walker;

use std::fmt;

use super::preprocess;

/// The most bytes one Rich Message holds: Python's `RICH_BYTE_LIMIT`.
pub(crate) const RICH_BYTE_LIMIT: usize = 32_768;

/// The most top-level blocks one Rich Message holds: Python's
/// `RICH_BLOCK_LIMIT`.
pub(crate) const RICH_BLOCK_LIMIT: usize = 500;

/// A block whose split leaves no room for its text beside the tags it is
/// wrapped in: Python's `ValueError`, which the provider reads as a text
/// that does not convert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unsplittable;

impl fmt::Display for Unsplittable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("byte_limit must leave room for wrapper tags")
    }
}

/// Python's `telegramify_rich(markdown)`: the HTML of each Rich Message
/// `markdown` is sent in, none where it renders to nothing.
///
/// # Errors
///
/// Where a block cannot be split (Python's `ValueError`).
pub(crate) fn telegramify_rich(markdown: &str) -> Result<Vec<String>, Unsplittable> {
    binned(markdown, RICH_BYTE_LIMIT, RICH_BLOCK_LIMIT)
}

/// Python's `_bin_blocks(_walk_blocks_from_markdown(markdown), ...)` under
/// the limits given: each message's HTML.
pub(crate) fn binned(
    markdown: &str,
    byte_limit: usize,
    block_limit: usize,
) -> Result<Vec<String>, Unsplittable> {
    let options = preprocess::rich_options();
    let text = preprocess::prepared(markdown, options, false);
    let events = preprocess::events(&text, options);
    let blocks = walker::RichWalker::default().walk_blocks(events.into_iter().map(|(e, _)| e));
    split::bin_blocks(blocks, byte_limit, block_limit)
}

/// Python's `html.escape(text, quote=False)`.
fn escape_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Python's `html.escape(text, quote=True)`.
fn escape_attr(text: &str) -> String {
    escape_text(text)
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// Python's `html.unescape` of a text [`escape_attr`] or [`escape_text`]
/// wrote, which is all the rich path unescapes: the five references they
/// write, read left to right, a reference's result never read again.
fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        plain.push_str(rest.get(..at).unwrap_or_default());
        let tail = rest.get(at..).unwrap_or_default();
        let known = [
            ("&amp;", '&'),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&quot;", '"'),
            ("&#x27;", '\''),
        ];
        let found = known
            .iter()
            .find(|(reference, _)| tail.starts_with(reference));
        let (c, length) = found.map_or(('&', 1), |(reference, c)| (*c, reference.len()));
        plain.push(c);
        rest = tail.get(length..).unwrap_or_default();
    }
    plain.push_str(rest);
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python (telegramify-markdown 1.4.4): telegramify_rich("# Title\n\n
    // **bold**") is one message, '<h1>Title</h1><p><b>bold</b></p>'; an
    // empty text none.
    #[test]
    fn a_text_is_one_rich_message() {
        assert_eq!(
            telegramify_rich("# Title\n\n**bold**"),
            Ok(vec!["<h1>Title</h1><p><b>bold</b></p>".to_owned()])
        );
        assert_eq!(telegramify_rich(""), Ok(Vec::new()));
    }

    // Python: html.unescape(html.escape(x)) is x, "&amp;copy;" read once.
    #[test]
    fn an_escaped_text_reads_back() {
        let text = "a < b && c > \"d\" 'e' &copy; &amp;";
        assert_eq!(unescape(&escape_attr(text)), text);
        assert_eq!(unescape(&escape_text(text)), text);
    }
}
