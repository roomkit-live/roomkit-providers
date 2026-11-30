//! What telegramify-markdown does to a Markdown text before its walk
//! (`converter.py`, `_parse`): LaTeX between `\[ \]` and `\( \)` turned
//! into Unicode math, `||spoilers||` into `<tg-spoiler>` tags outside code,
//! and the `$` and `~` delimiters chat text rarely means escaped until the
//! parser reads none.
//!
//! Positions are bytes of the UTF-8 text, as pyromark gives the parser's
//! ranges; every delimiter looked for is ASCII, so a byte position is
//! always at a character's start.

#![expect(
    clippy::indexing_slicing,
    clippy::string_slice,
    reason = "a port of Python's index arithmetic over a text's bytes: each index is a \
              parser's range or a position found in the text, at a character's start"
)]

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag};

use super::latex;
use super::python::strip;

/// The parser's options: pyromark's `ENABLE_TABLES`,
/// `ENABLE_STRIKETHROUGH`, `ENABLE_TASKLISTS` and `ENABLE_MATH`
/// (telegramify-markdown's `STANDARD_OPTIONS`).
pub(super) fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
}

/// The rich path's options: [`options`] and `ENABLE_FOOTNOTES`
/// (telegramify-markdown's `RICH_OPTIONS`).
pub(super) fn rich_options() -> Options {
    options() | Options::ENABLE_FOOTNOTES
}

/// The parser's events over `text` read with `options`, each with its
/// source range.
pub(super) fn events(text: &str, options: Options) -> Vec<(Event<'_>, Range<usize>)> {
    Parser::new_ext(text, options).into_offset_iter().collect()
}

/// Python's `_parse` before the walk: the text the walk reads, its LaTeX
/// turned into Unicode first where `latex` says so (`latex_escape`), read
/// with `options`.
pub(super) fn prepared(markdown: &str, options: Options, latex: bool) -> String {
    let mut text = if latex {
        escape_latex(markdown)
    } else {
        markdown.to_owned()
    };
    text = preprocess_spoilers(&text, options);
    loop {
        let offsets = literal_delimiters(&text, options);
        if offsets.is_empty() {
            return text;
        }
        text = escape_at(&text, offsets);
    }
}

/// Python's `_escape_latex`: in each stretch between blank lines, each
/// `\[...\]` then each `\(...\)` holding a command the conversion knows,
/// written as display (`$$...$$`) or inline (`$...$`) math in Unicode.
fn escape_latex(text: &str) -> String {
    let pieces = text.split("\n\n").map(|piece| {
        let piece = substitute(piece, "\\[", "\\]", |content| {
            format!("$${}$$", strip(&latex::convert(content)))
        });
        substitute(&piece, "\\(", "\\)", |content| {
            format!("${}$", strip(&latex::convert(content)).trim_matches('\n'))
        })
    });
    pieces.collect::<Vec<_>>().join("\n\n")
}

/// Python's `re.sub` of `open(.*?)close` (dot matching line breaks) in
/// `text`: each match whose content holds a known command written by
/// `convert`, the others as they were.
fn substitute(text: &str, open: &str, close: &str, convert: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(close) else {
            break;
        };
        let content = &after[..end];
        out.push_str(&rest[..start]);
        if latex::contains_symbols(content) {
            out.push_str(&convert(content));
        } else {
            out.push_str(&rest[start..start + open.len() + end + close.len()]);
        }
        rest = &after[end + close.len()..];
    }
    out.push_str(rest);
    out
}

/// Python's `_code_regions`: the byte ranges the parser reads as code, a
/// code block's or an inline code span's.
fn code_regions(text: &str, options: Options) -> Vec<Range<usize>> {
    let events = events(text, options);
    let code = events
        .into_iter()
        .filter(|(event, _)| matches!(event, Event::Start(Tag::CodeBlock(_)) | Event::Code(_)));
    code.map(|(_, range)| range).collect()
}

/// Python's `_preprocess_spoilers`: each `||...||` outside code written
/// between `<tg-spoiler>` tags.
fn preprocess_spoilers(text: &str, options: Options) -> String {
    if !text.contains("||") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for region in code_regions(text, options) {
        out.push_str(&spoilers(&text[cursor..region.start]));
        out.push_str(&text[region.clone()]);
        cursor = region.end;
    }
    out.push_str(&spoilers(&text[cursor..]));
    out
}

/// Python's `_SPOILER_RE.sub(_spoiler_replacement, text)`:
/// `(?<![\\])\|\|(.+?)\|\|`, dot matching line breaks.
fn spoilers(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at + 1 < bytes.len() {
        let opens = bytes[at] == b'|' && bytes[at + 1] == b'|';
        if !opens || (at > 0 && bytes[at - 1] == b'\\') {
            at += 1;
            continue;
        }
        // The content is at least one character: its closing `||` starts
        // past the first character after the opening one.
        let Some(first) = text[at + 2..].chars().next() else {
            break;
        };
        let content_from = at + 2;
        let search_from = content_from + first.len_utf8();
        let Some(found) = text[search_from..].find("||") else {
            at += 1;
            continue;
        };
        let content_to = search_from + found;
        out.push_str(&text[copied..at]);
        out.push_str(&spoiler_replacement(
            &text[at..content_to + 2],
            &text[content_from..content_to],
        ));
        at = content_to + 2;
        copied = at;
    }
    out.push_str(&text[copied..]);
    out
}

/// Python's `_spoiler_replacement`: the content between tags, the line
/// breaks at its edges (with the whitespace and blockquote markers around
/// them) left outside; the match as it was where nothing else is left.
fn spoiler_replacement(whole: &str, content: &str) -> String {
    let leading = leading_breaks(content);
    let rest = &content[leading..];
    let trailing = trailing_breaks_start(rest);
    let body = &rest[..trailing];
    if body.is_empty() {
        return whole.to_owned();
    }
    format!(
        "{}<tg-spoiler>{body}</tg-spoiler>{}",
        &content[..leading],
        &rest[trailing..]
    )
}

/// The length of the line break at `text`'s start (`\r\n`, `\r` or `\n`)
/// with the blockquote markers that follow it (`([ \t]*>[ \t]?)*`), or
/// `None` where no line break starts it.
fn line_break(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = match bytes {
        [b'\r', b'\n', ..] => 2,
        [b'\r' | b'\n', ..] => 1,
        _ => return None,
    };
    loop {
        let spaces = bytes[at..]
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        if bytes.get(at + spaces) != Some(&b'>') {
            return Some(at);
        }
        at += spaces + 1;
        if matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
    }
}

fn blanks(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|&&b| b == b' ' || b == b'\t')
        .count()
}

/// The length of `((?:[ \t]*LINE_BREAK)*)` at `text`'s start, as greedy
/// as Python reads it.
fn leading_breaks(text: &str) -> usize {
    let mut at = 0;
    loop {
        let spaces = blanks(&text.as_bytes()[at..]);
        match line_break(&text[at + spaces..]) {
            Some(length) => at += spaces + length,
            None => return at,
        }
    }
}

/// Where `((?:LINE_BREAK[ \t]*)*)` at `text`'s end starts: the first
/// position the rest of `text` is made of line breaks and blanks alone, as
/// the lazy middle of Python's pattern leaves it.
fn trailing_breaks_start(text: &str) -> usize {
    let starts = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    starts
        .into_iter()
        .find(|&at| only_breaks(&text[at..]))
        .unwrap_or(text.len())
}

/// Whether `text` is wholly `(?:LINE_BREAK[ \t]*)*`.
fn only_breaks(text: &str) -> bool {
    let mut at = 0;
    while at < text.len() {
        let Some(length) = line_break(&text[at..]) else {
            return false;
        };
        at += length;
        at += blanks(&text.as_bytes()[at..]);
    }
    true
}

/// Python's `_literal_delimiters`: the byte offsets of the `~` of a
/// strikethrough opened by one tilde, and of the `$` of inline math a digit
/// follows, both ends of each.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other event holds no delimiter Python reads as text"
)]
fn literal_delimiters(text: &str, options: Options) -> Vec<usize> {
    if !text.contains('$') && !text.contains('~') {
        return Vec::new();
    }
    let source = text.as_bytes();
    let mut offsets = Vec::new();
    for (event, range) in events(text, options) {
        let literal = match event {
            Event::Start(Tag::Strikethrough) => source.get(range.start + 1) != Some(&b'~'),
            Event::InlineMath(_) => source.get(range.end).is_some_and(u8::is_ascii_digit),
            _ => false,
        };
        if literal {
            offsets.extend([range.start, range.end - 1]);
        }
    }
    offsets
}

/// Python's `_escape_at`: a backslash before each byte offset of `text`.
fn escape_at(text: &str, mut offsets: Vec<usize>) -> String {
    offsets.sort_unstable();
    let mut out = String::with_capacity(text.len() + offsets.len());
    let mut from = 0;
    for offset in offsets {
        out.push_str(&text[from..offset]);
        out.push('\\');
        from = offset;
    }
    out.push_str(&text[from..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python (telegramify-markdown 1.4.0): "a ||b|| c" becomes
    // "a <tg-spoiler>b</tg-spoiler> c"; an escaped opening is no spoiler;
    // inside code nothing changes.
    #[test]
    fn spoilers_outside_code_are_tagged() {
        assert_eq!(
            preprocess_spoilers("a ||b|| c", options()),
            "a <tg-spoiler>b</tg-spoiler> c"
        );
        assert_eq!(preprocess_spoilers("\\||b|| c", options()), "\\||b|| c");
        assert_eq!(preprocess_spoilers("`||b||`", options()), "`||b||`");
    }

    // Python: the line breaks at a spoiler's edges stay outside its tags,
    // and a spoiler of line breaks alone stays as it was.
    #[test]
    fn a_spoiler_s_edge_breaks_stay_outside() {
        assert_eq!(spoilers("||\nx\n||"), "\n<tg-spoiler>x</tg-spoiler>\n");
        assert_eq!(spoilers("||\n||"), "||\n||");
    }

    // Python: "$10.49 (~$11.20) each" reads as two prices, their dollars
    // escaped; "$10 and $11" is no math to begin with.
    #[test]
    fn a_price_is_no_math() {
        assert_eq!(
            prepared("$10.49 (~$11.20) each", options(), true),
            "\\$10.49 (~\\$11.20) each"
        );
        assert_eq!(prepared("$10 and $11", options(), true), "$10 and $11");
    }
}
