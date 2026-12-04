//! How telegramify-markdown's rich path (`rich.py`) puts a text's blocks
//! in Rich Messages: `_bin_blocks`, which fills each message up to its
//! bytes and blocks, and `_split_oversized_block`, which cuts a block past
//! a message's bytes as valid Rich HTML: a paragraph by its inline HTML, a
//! code block by its text, a list, a quote or a table by its children.
//!
//! What it reads is the HTML its walker wrote, never an author's: every
//! text in it is escaped, every tag one the walker writes.

#![expect(
    clippy::string_slice,
    reason = "a port of Python's index arithmetic over the walker's HTML: each index is a \
              position found in it of an ASCII character (`<`, `>`, a tag's name)"
)]

use super::inline::{fragment_to_text, split_inline_html, split_text_by_escaped_bytes};
use super::{Unsplittable, escape_text, unescape};
use crate::render::python::strip;

/// The depth past which a container is no longer split: Python's
/// `_MAX_SPLIT_DEPTH`, Telegram's nesting limit.
const MAX_SPLIT_DEPTH: usize = 16;

/// Python's `_bin_blocks` in `html` mode: `blocks` put in messages of at
/// most `byte_limit` bytes and `block_limit` blocks, in order; a block
/// past `byte_limit` split first and each of its parts sent alone.
///
/// # Errors
///
/// Where a block's split leaves no room for its text beside its tags
/// (Python's `ValueError`).
pub(super) fn bin_blocks(
    blocks: Vec<String>,
    byte_limit: usize,
    block_limit: usize,
) -> Result<Vec<String>, Unsplittable> {
    if blocks.is_empty() {
        return Ok(Vec::new());
    }
    let total: usize = blocks.iter().map(String::len).sum();
    if total <= byte_limit && blocks.len() <= block_limit {
        return Ok(vec![blocks.concat()]);
    }
    let mut chunks = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut current_bytes = 0;
    for block in blocks {
        if block.len() > byte_limit {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current).concat());
                current_bytes = 0;
            }
            let split = split_oversized_block(&block, byte_limit, 0)?;
            if split.is_empty() {
                chunks.push(block);
            } else {
                chunks.extend(split);
            }
            continue;
        }
        if current_bytes + block.len() > byte_limit || current.len() + 1 > block_limit {
            chunks.push(std::mem::take(&mut current).concat());
            current_bytes = 0;
        }
        current_bytes += block.len();
        current.push(block);
    }
    if !current.is_empty() {
        chunks.push(current.concat());
    }
    Ok(chunks)
}

/// Python's `_split_oversized_block`: `block` cut in parts of at most
/// `byte_limit` bytes each where it can be; none where it cannot, the
/// caller then sending it whole.
fn split_oversized_block(
    block: &str,
    byte_limit: usize,
    depth: usize,
) -> Result<Vec<String>, Unsplittable> {
    if let Some(paragraph) = wrapped(block, "<p>", "</p>") {
        let budget = byte_limit.checked_sub("<p></p>".len());
        let parts = match split_inline_html(paragraph, budget) {
            Some(parts) => parts,
            None => split_text_by_escaped_bytes(&fragment_to_text(paragraph), budget)?
                .iter()
                .map(|part| escape_text(part))
                .collect(),
        };
        let parts = parts.into_iter().filter(|part| !part.is_empty());
        return Ok(parts.map(|part| format!("<p>{part}</p>")).collect());
    }
    if let Some((open, content, close)) = pre_text(block) {
        // A long info string can leave no room for code text.
        let Some(budget) = byte_limit
            .checked_sub(open.len() + close.len())
            .filter(|&budget| budget > 0)
        else {
            return Ok(Vec::new());
        };
        let parts = split_text_by_escaped_bytes(&unescape(content), Some(budget))?;
        let parts = parts.into_iter().filter(|part| !part.is_empty());
        return Ok(parts
            .map(|part| format!("{open}{}{close}", escape_text(&part)))
            .collect());
    }
    if depth < MAX_SPLIT_DEPTH
        && let Some(container) = container(block)
    {
        return split_container(&container, byte_limit, depth);
    }
    Ok(Vec::new())
}

/// Python's `_extract_wrapped_text`: what is between `open` and `close`
/// where `text` starts with the one and ends with the other.
fn wrapped<'t>(text: &'t str, open: &str, close: &str) -> Option<&'t str> {
    if text.len() < open.len() + close.len() {
        return None;
    }
    text.strip_prefix(open)?.strip_suffix(close)
}

/// Python's `_extract_pre_text`: a code block's opening tags, its text and
/// its closing tags. A block with a language is matched first, closed by
/// `</code></pre>`; then one without, closed by `</pre>` (telegramify-markdown
/// 1.4.4).
fn pre_text(block: &str) -> Option<(&str, &str, &str)> {
    code_with_language(block).or_else(|| {
        block.starts_with("<pre>").then_some(())?;
        wrapped_at(block, "<pre>".len(), "</pre>")
    })
}

/// `<pre><code class="…">`, its text and `</code></pre>`, the class not
/// empty.
fn code_with_language(block: &str) -> Option<(&str, &str, &str)> {
    const OPEN: &str = "<pre><code class=\"";
    let class = block.strip_prefix(OPEN)?;
    let quote = class.find('"').filter(|&quote| quote > 0)?;
    class[quote..].starts_with("\">").then_some(())?;
    wrapped_at(block, OPEN.len() + quote + 2, "</code></pre>")
}

/// `block` as its first `open_end` bytes, what follows, and `close`, where
/// it ends with `close` after them.
fn wrapped_at<'b>(
    block: &'b str,
    open_end: usize,
    close: &'static str,
) -> Option<(&'b str, &'b str, &'b str)> {
    if block.len() < open_end + close.len() || !block.ends_with(close) {
        return None;
    }
    let content_end = block.len() - close.len();
    Some((&block[..open_end], &block[open_end..content_end], close))
}

/// A splittable container: its opening tag, what it holds, its closing
/// tag and its name (Python's `_extract_container`).
struct Container<'b> {
    open: &'b str,
    inner: &'b str,
    close: String,
    tag: &'static str,
}

/// Python's `_extract_container`: `block` as one list, quote or table
/// whose closing tag pairs with its opening one.
fn container(block: &str) -> Option<Container<'_>> {
    let tag = ["blockquote", "ul", "ol", "table"]
        .into_iter()
        .find(|tag| open_tag_end(block, tag).is_some())?;
    let open_end = open_tag_end(block, tag)?;
    let close = format!("</{tag}>");
    if !block.ends_with(&close) || find_tag_end(block, 0, tag) != block.len() {
        return None;
    }
    let inner = block.get(open_end..block.len() - close.len())?;
    Some(Container {
        open: &block[..open_end],
        inner,
        close,
        tag,
    })
}

/// Where the opening tag `<tag ...>` that starts `block` ends (Python's
/// `_CONTAINER_OPEN_RE`), a quoted attribute value read whole.
fn open_tag_end(block: &str, tag: &str) -> Option<usize> {
    let rest = block.strip_prefix('<')?.strip_prefix(tag)?;
    let at = block.len() - rest.len();
    if rest.starts_with('>') {
        return Some(at + 1);
    }
    let first = rest.chars().next()?;
    if !crate::render::python::is_space(first) {
        return None;
    }
    super::inline::attributes_end(block, at + first.len_utf8())
        .and_then(|end| block[end..].starts_with('>').then_some(end + 1))
}

/// Python's `_split_container`: `container` cut by its children, each part
/// wrapped in its tags again, an ordered list numbered on from the parts
/// before it; none where it cannot be cut in two or more.
fn split_container(
    container: &Container<'_>,
    byte_limit: usize,
    depth: usize,
) -> Result<Vec<String>, Unsplittable> {
    let children = heuristic_html_blocks(container.inner);
    if children.is_empty() {
        return Ok(Vec::new());
    }
    let items = |children: &[String]| children.iter().filter(|c| c.starts_with("<li")).count();
    let total_items = items(&children);
    let widest_open = container
        .open
        .len()
        .max(reopen_tag(container.open, container.tag, total_items).len());
    let budget = byte_limit
        .checked_sub(widest_open + container.close.len())
        .filter(|&budget| budget > 0);
    let Some(budget) = budget else {
        return Ok(Vec::new());
    };
    let mut expanded = Vec::new();
    for child in children {
        if child.len() > budget {
            let pieces = split_oversized_block(&child, budget, depth + 1)?;
            if pieces.is_empty() {
                expanded.push(child);
            } else {
                expanded.extend(pieces);
            }
        } else {
            expanded.push(child);
        }
    }
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut current = Vec::new();
    let mut current_bytes = 0;
    for child in expanded {
        if !current.is_empty() && current_bytes + child.len() > budget {
            groups.push(std::mem::take(&mut current));
            current_bytes = 0;
        }
        current_bytes += child.len();
        current.push(child);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    if groups.len() <= 1 {
        return Ok(Vec::new());
    }
    let mut blocks = Vec::new();
    let mut items_before = 0;
    for group in groups {
        let open = reopen_tag(container.open, container.tag, items_before);
        blocks.push(format!("{open}{}{}", group.concat(), container.close));
        items_before += items(&group);
    }
    Ok(blocks)
}

/// Python's `_reopen_tag`: an ordered list's opening tag numbered on from
/// the `items_before` items of the parts before it. The walker writes it
/// `<ol start="N">`, the one form this reads.
fn reopen_tag(open: &str, tag: &str, items_before: usize) -> String {
    if tag != "ol" || items_before == 0 {
        return open.to_owned();
    }
    let number = open
        .strip_prefix("<ol start=\"")
        .and_then(|rest| rest.strip_suffix("\">"))
        .and_then(|digits| digits.parse::<u128>().ok());
    match number {
        Some(start) => format!("<ol start=\"{}\">", start + items_before as u128),
        None => open.to_owned(),
    }
}

/// Python's `_heuristic_html_blocks`: the top-level blocks of the HTML
/// `html`, each a tag and what it holds up to its closing tag (`<hr>` and
/// `<img>` up to their `>`), or a run of text that is not only whitespace.
/// Python tells its block tags from the others only to read each the same
/// way.
pub(super) fn heuristic_html_blocks(html: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut at = 0;
    while at < html.len() {
        if !html[at..].starts_with('<') {
            let next = html[at..].find('<').map_or(html.len(), |found| at + found);
            let fragment = &html[at..next];
            if !strip(fragment).is_empty() {
                blocks.push(fragment.to_owned());
            }
            at = next;
            continue;
        }
        let Some(name) = tag_name(&html[at..]) else {
            let next = html[at + 1..]
                .find('<')
                .map_or(html.len(), |found| at + 1 + found);
            blocks.push(html[at..next].to_owned());
            at = next;
            continue;
        };
        let name = name.to_ascii_lowercase();
        let end = if name == "hr" || name == "img" {
            html[at..]
                .find('>')
                .map_or(html.len(), |close| at + close + 1)
        } else {
            find_tag_end(html, at, &name)
        };
        blocks.push(html[at..end].to_owned());
        at = end;
    }
    blocks
}

/// The name of the tag `text` starts with: `<([a-zA-Z][a-zA-Z0-9-]*)`.
fn tag_name(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('<')?;
    if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let length = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(rest.len());
    Some(&rest[..length])
}

/// Python's `_find_tag_end`: where the element `tag` opened at `start`
/// ends, its closing tag included, nested elements of the same name
/// counted; the text's end where it is never closed.
pub(super) fn find_tag_end(html: &str, start: usize, tag: &str) -> usize {
    let mut depth: i64 = 0;
    let mut at = start;
    while let Some((closing, after)) = next_tag(html, at, tag) {
        if closing {
            depth -= 1;
            if depth == 0 {
                return html[after - 1..]
                    .find('>')
                    .map_or(html.len(), |close| after - 1 + close + 1);
            }
        } else {
            depth += 1;
        }
        at = after;
    }
    html.len()
}

/// The next match from `from` of `<(/?)(tag)(?:\s|>|/>)`: whether it
/// closes, and where it ends.
fn next_tag(html: &str, from: usize, tag: &str) -> Option<(bool, usize)> {
    let mut at = from;
    while let Some(found) = html[at..].find('<') {
        let start = at + found;
        let rest = &html[start + 1..];
        let (closing, rest) = match rest.strip_prefix('/') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        if let Some(after_name) = rest.strip_prefix(tag) {
            let ending = after_name.chars().next();
            let length = match ending {
                Some('>') => Some(1),
                Some('/') if after_name.starts_with("/>") => Some(2),
                Some(c) if crate::render::python::is_space(c) => Some(c.len_utf8()),
                _ => None,
            };
            if let Some(length) = length {
                let end = html.len() - after_name.len() + length;
                return Some((closing, end));
            }
        }
        at = start + 1;
    }
    None
}
