//! A paragraph's inline Rich HTML cut under a byte budget
//! (telegramify-markdown's `_split_inline_html` and `_inline_tokens`), a
//! text cut by the bytes it has once escaped
//! (`_split_text_by_escaped_utf8_bytes`), and the text a fragment shows
//! (`_html_fragment_to_text`).

#![expect(
    clippy::string_slice,
    clippy::indexing_slicing,
    reason = "a port of Python's index arithmetic over the walker's HTML: each index is a \
              token's bounds, found at a character's start"
)]

use super::{Unsplittable, unescape};
use crate::render::python::{is_decimal, is_space};

/// The longest run of whitespace or of other text one token holds:
/// `\s{1,64}` and `[^<&\s]{1,64}`.
const RUN: usize = 64;

/// What a token of inline HTML is: Python's `kind`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Close,
    Br,
    Void,
    Space,
    Text,
}

/// One token: its text, its kind and its tag's lowercase name.
struct Token<'f> {
    text: &'f str,
    kind: Kind,
    name: String,
}

/// The tags written with no closing one: Python's `_VOID_TAGS`.
const VOID_TAGS: [&str; 4] = ["br", "hr", "img", "wbr"];

/// Where the attributes from `from` end, read as
/// `(?:"[^"]*"|'[^']*'|[^>"'])*` reads them: up to a `>`, a quote never
/// closed, or the text's end.
pub(super) fn attributes_end(text: &str, from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        let Some(c) = text.get(at..)?.chars().next() else {
            return Some(at);
        };
        match c {
            '>' => return Some(at),
            '"' | '\'' => match text[at + 1..].find(c) {
                Some(close) => at += 1 + close + 1,
                None => return Some(at),
            },
            other => at += other.len_utf8(),
        }
    }
}

/// The end of the tag starting `text` at `at`, and its name:
/// `</?([A-Za-z][A-Za-z0-9-]*)(?:\s(?:"[^"]*"|'[^']*'|[^>"'])*)?/?>`.
fn tag_end(text: &str, at: usize) -> Option<(usize, &str)> {
    let rest = text[at..].strip_prefix('<')?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let length = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(rest.len());
    let name = &rest[..length];
    let after = text.len() - rest.len() + length;
    let tail = &text[after..];
    if tail.starts_with('>') {
        return Some((after + 1, name));
    }
    if tail.starts_with("/>") {
        return Some((after + 2, name));
    }
    let space = tail.chars().next().filter(|&c| is_space(c))?;
    let end = attributes_end(text, after + space.len_utf8())?;
    text[end..].starts_with('>').then_some((end + 1, name))
}

/// The end of the character reference starting `text` at `at`:
/// `&(?:#\d+|#[xX][0-9a-fA-F]+|[A-Za-z][A-Za-z0-9]*);`.
fn reference_end(text: &str, at: usize) -> Option<usize> {
    let rest = text[at..].strip_prefix('&')?;
    let body = |rest: &str, first: fn(char) -> bool, then: fn(char) -> bool| {
        let mut chars = rest.char_indices();
        let (_, c) = chars.next()?;
        if !first(c) {
            return None;
        }
        let length = rest.find(|c: char| !then(c)).unwrap_or(rest.len());
        rest[length..].starts_with(';').then_some(length + 1)
    };
    let length = if let Some(number) = rest.strip_prefix('#') {
        body(number, is_decimal, is_decimal)
            .or_else(|| {
                let hex = number.strip_prefix(['x', 'X'])?;
                let digit = |c: char| c.is_ascii_hexdigit();
                body(hex, digit, digit).map(|length| length + 1)
            })
            .map(|length| length + 1)?
    } else {
        body(
            rest,
            |c| c.is_ascii_alphabetic(),
            |c| c.is_ascii_alphanumeric(),
        )?
    };
    Some(at + 1 + length)
}

/// The end of the run from `at` of at most [`RUN`] characters `keep`
/// keeps; `at` where it keeps none.
fn run_end(text: &str, at: usize, keep: impl Fn(char) -> bool) -> usize {
    let taken = text[at..].char_indices().take(RUN).find(|&(_, c)| !keep(c));
    if let Some((stop, _)) = taken {
        return at + stop;
    }
    at + text[at..]
        .chars()
        .take(RUN)
        .map(char::len_utf8)
        .sum::<usize>()
}

/// Python's `_inline_tokens`: `fragment` as its tags, character
/// references, whitespace runs and other runs.
fn tokens(fragment: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(c) = fragment[at..].chars().next() {
        let (end, kind, name) = if let Some((end, name)) = tag_end(fragment, at) {
            let name = name.to_ascii_lowercase();
            let text = &fragment[at..end];
            let kind = if text.starts_with("</") {
                Kind::Close
            } else if name == "br" {
                Kind::Br
            } else if text.ends_with("/>") || VOID_TAGS.contains(&name.as_str()) {
                Kind::Void
            } else {
                Kind::Open
            };
            (end, kind, name)
        } else if let Some(end) = reference_end(fragment, at) {
            (end, Kind::Text, String::new())
        } else if is_space(c) {
            (run_end(fragment, at, is_space), Kind::Space, String::new())
        } else if c == '<' || c == '&' {
            (at + 1, Kind::Text, String::new())
        } else {
            let other = |c: char| c != '<' && c != '&' && !is_space(c);
            (run_end(fragment, at, other), Kind::Text, String::new())
        };
        tokens.push(Token {
            text: &fragment[at..end],
            kind,
            name,
        });
        at = end;
    }
    tokens
}

/// The tags open at a cut, each with its closing tag.
type Stack<'f> = Vec<(&'f str, String)>;

/// Python's `_split_inline_html`: `fragment` in parts of at most `budget`
/// bytes, each closing the tags open where it is cut and the next opening
/// them again; cut after a line break, else after whitespace, else after
/// any token. `None` where `fragment` is not well formed or a part cannot
/// hold a token beside the tags it opens and closes. A `budget` of `None`
/// is Python's below zero: no token fits it.
pub(super) fn split_inline_html(fragment: &str, budget: Option<usize>) -> Option<Vec<String>> {
    let tokens = tokens(fragment);
    let Some(budget) = budget else {
        return tokens.is_empty().then(Vec::new);
    };
    let mut parts = Vec::new();
    let mut carried: Stack<'_> = Vec::new();
    let mut start = 0;
    while start < tokens.len() {
        let mut stack = carried.clone();
        let mut size: usize = stack.iter().map(|(open, _)| open.len()).sum();
        let mut reserve: usize = stack.iter().map(|(_, closer)| closer.len()).sum();
        let mut line_cut = None;
        let mut space_cut = None;
        let mut end = start;
        while let Some(token) = tokens.get(end) {
            let mut next = stack.clone();
            let mut next_reserve = reserve;
            match token.kind {
                Kind::Close => {
                    let closer = format!("</{}>", token.name);
                    if next.last().is_none_or(|(_, last)| *last != closer) {
                        return None;
                    }
                    next.pop();
                    next_reserve -= closer.len();
                }
                Kind::Open => {
                    let closer = format!("</{}>", token.name);
                    next_reserve += closer.len();
                    next.push((token.text, closer));
                }
                Kind::Br | Kind::Void | Kind::Space | Kind::Text => {}
            }
            if size + token.text.len() + next_reserve > budget {
                break;
            }
            size += token.text.len();
            stack = next;
            reserve = next_reserve;
            end += 1;
            match token.kind {
                Kind::Br => line_cut = Some((end, stack.clone())),
                Kind::Space => space_cut = Some((end, stack.clone())),
                Kind::Open | Kind::Close | Kind::Void | Kind::Text => {}
            }
        }
        let (cut, cut_stack) = if end == tokens.len() {
            if !stack.is_empty() {
                return None;
            }
            (end, stack)
        } else if end == start {
            return None;
        } else {
            line_cut.or(space_cut).unwrap_or((end, stack))
        };
        let mut part: String = carried.iter().map(|(open, _)| *open).collect();
        part.extend(tokens[start..cut].iter().map(|token| token.text));
        part.extend(cut_stack.iter().rev().map(|(_, closer)| closer.as_str()));
        parts.push(part);
        start = cut;
        carried = cut_stack;
    }
    Some(parts)
}

/// The bytes `c` takes once escaped as a text is (`html.escape(c,
/// quote=False)`).
fn escaped_len(c: char) -> usize {
    match c {
        '&' => "&amp;".len(),
        '<' => "&lt;".len(),
        '>' => "&gt;".len(),
        other => other.len_utf8(),
    }
}

/// Python's `_split_text_by_escaped_utf8_bytes`: `text` in parts of at
/// most `budget` bytes once escaped, a character never cut.
///
/// # Errors
///
/// A `budget` of no byte, or below zero (`None`): Python's `ValueError`.
pub(super) fn split_text_by_escaped_bytes(
    text: &str,
    budget: Option<usize>,
) -> Result<Vec<String>, Unsplittable> {
    let budget = budget.filter(|&budget| budget > 0).ok_or(Unsplittable)?;
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_bytes = 0;
    for c in text.chars() {
        let size = escaped_len(c);
        if !current.is_empty() && current_bytes + size > budget {
            chunks.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current.push(c);
        current_bytes += size;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    Ok(chunks)
}

/// Python's `_html_fragment_to_text` (`HTMLParser`'s data, character
/// references read): the text between the tags of `fragment`, unescaped.
/// The walker escapes every text it writes and every attribute's value, so
/// each `<` opens a tag and each `>` closes one.
pub(super) fn fragment_to_text(fragment: &str) -> String {
    let mut text = String::new();
    let mut rest = fragment;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        rest = rest[open..]
            .find('>')
            .map_or("", |close| &rest[open + close + 1..]);
    }
    text.push_str(rest);
    unescape(&text)
}
