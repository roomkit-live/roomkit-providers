//! telegramify-markdown's pipeline (`pipeline.py`, `entity.py`), ported:
//! the converted text cut into the messages it is sent in. Each code block
//! of at least [`CODE_BLOCK_FILE_LINES`] lines becomes a file of its own;
//! the text around it is split under [`MAX_MESSAGE_LENGTH`] UTF-16 code
//! units, at a line break where one fits, its entities clipped to each
//! part.

#![expect(
    clippy::indexing_slicing,
    clippy::string_slice,
    reason = "a port of Python's index arithmetic over a text's characters: each index is bounded \
              by the table it reads, as Python's"
)]

use super::python::strip;
use super::walker::Segment;
use super::{CODE_BLOCK_FILE_LINES, MAX_MESSAGE_LENGTH, MessageEntity, Piece, files, utf16_len};

/// A Markdown text as the messages it is sent in: telegramify-markdown's
/// `telegramify(text, render_mermaid=False, min_file_lines=40)`, as
/// RoomKit's Python provider calls it. A Mermaid diagram stays in the text
/// as a code block.
#[must_use]
pub(crate) fn telegramify(markdown: &str) -> Vec<Piece> {
    let walked = super::walk(markdown);
    let (text, entities) = (walked.text.as_str(), walked.entities.as_slice());
    let filed = walked.segments.iter().filter(|segment| {
        !segment.mermaid && segment.raw_code.split('\n').count() >= CODE_BLOCK_FILE_LINES
    });
    let mut pieces = Vec::new();
    let (mut cursor, mut cursor_utf16) = (0, 0);
    for segment in filed {
        if segment.text.start > cursor {
            let bounds = (
                cursor,
                segment.text.start,
                cursor_utf16,
                segment.utf16.start,
            );
            push_text(&mut pieces, text, entities, bounds);
        }
        pieces.push(file_of(segment));
        cursor = segment.text.end;
        cursor_utf16 = segment.utf16.end;
    }
    if cursor < text.len() {
        let bounds = (cursor, text.len(), cursor_utf16, utf16_len(text));
        push_text(&mut pieces, text, entities, bounds);
    }
    pieces
}

/// Python's `_handle_code_block`: the code block as a file.
fn file_of(segment: &Segment) -> Piece {
    Piece::File {
        file_name: files::file_name(&segment.raw_code, &segment.language),
        file_data: segment.raw_code.as_bytes().to_vec(),
    }
}

/// The text between two code blocks sent as files, `(start, end,
/// utf16_start, utf16_end)` its bounds, as the messages it is split in.
fn push_text(
    pieces: &mut Vec<Piece>,
    text: &str,
    entities: &[MessageEntity],
    (start, end, utf16_start, utf16_end): (usize, usize, usize, usize),
) {
    let clipped = clip(entities, utf16_start, utf16_end);
    let (chunk, chunk_entities) = strip_newlines(&text[start..end], clipped);
    if chunk.is_empty() {
        return;
    }
    for (part, part_entities) in split_entities(chunk, &chunk_entities, MAX_MESSAGE_LENGTH) {
        let (part, part_entities) = strip_newlines(part, part_entities);
        if !part.is_empty() {
            pieces.push(Piece::Text {
                text: part.to_owned(),
                entities: part_entities,
            });
        }
    }
}

/// Python's `_slice_text_entities`' entities: those that overlap
/// `[from, to)`, clipped to it and counted from its start.
fn clip(entities: &[MessageEntity], from: usize, to: usize) -> Vec<MessageEntity> {
    let clipped = entities.iter().filter_map(|entity| {
        let (start, end) = (entity.offset, entity.offset + entity.length);
        if end <= from || start >= to {
            return None;
        }
        let (start, end) = (start.max(from), end.min(to));
        (end > start).then(|| MessageEntity {
            offset: start - from,
            length: end - start,
            ..entity.clone()
        })
    });
    clipped.collect()
}

/// Python's `_strip_newlines_adjust`: the text without its leading and
/// trailing line breaks, its entities moved and clipped to what is left.
fn strip_newlines(text: &str, entities: Vec<MessageEntity>) -> (&str, Vec<MessageEntity>) {
    let stripped = text.trim_matches('\n');
    if stripped.len() == text.len() {
        return (text, entities);
    }
    if stripped.is_empty() {
        return (stripped, Vec::new());
    }
    let leading = text.len() - text.trim_start_matches('\n').len();
    let length = utf16_len(stripped);
    let moved = entities.into_iter().filter_map(|entity| {
        let start = entity.offset.checked_sub(leading);
        let end = (entity.offset + entity.length).checked_sub(leading)?;
        let start = start.unwrap_or(0);
        if end == 0 || start >= length {
            return None;
        }
        let end = end.min(length);
        (end > start).then(|| MessageEntity {
            offset: start,
            length: end - start,
            ..entity
        })
    });
    (stripped, moved.collect())
}

/// Python's `split_entities(text, entities, max_utf16_len)`: the text in
/// parts of at most `max` UTF-16 code units, cut after the last line break
/// that fits, or at the limit where none does; the entities clipped to each
/// part; the parts of whitespace alone left out.
fn split_entities<'t>(
    text: &'t str,
    entities: &[MessageEntity],
    max: usize,
) -> Vec<(&'t str, Vec<MessageEntity>)> {
    if utf16_len(text) <= max {
        if strip(text).is_empty() {
            return Vec::new();
        }
        return vec![(text, entities.to_vec())];
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    // The UTF-16 offset of each character, and of the end.
    let mut offsets = Vec::with_capacity(chars.len() + 1);
    let mut total = 0;
    for &(_, c) in &chars {
        offsets.push(total);
        total += c.len_utf16();
    }
    offsets.push(total);
    let byte_at = |index: usize| chars.get(index).map_or(text.len(), |&(at, _)| at);
    let breaks: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter(|(_, (_, c))| *c == '\n')
        .map(|(index, _)| index + 1)
        .collect();
    let mut parts = Vec::new();
    for (from, to) in ranges(&offsets, &breaks, max) {
        let part = &text[byte_at(from)..byte_at(to)];
        let clipped = clip(entities, offsets[from], offsets[to]);
        if !strip(part).is_empty() {
            parts.push((part, clipped));
        }
    }
    parts
}

/// The character ranges Python's greedy packing cuts: from each start,
/// the last line break within the budget, else the last character within
/// it, else one character.
fn ranges(offsets: &[usize], breaks: &[usize], max: usize) -> Vec<(usize, usize)> {
    let count = offsets.len() - 1;
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < count {
        let budget = offsets[start] + max;
        if offsets[count] <= budget {
            ranges.push((start, count));
            break;
        }
        let fitting = breaks
            .iter()
            .filter(|&&at| at > start)
            .take_while(|&&at| offsets[at] <= budget)
            .last()
            .copied();
        let cut = match fitting {
            Some(at) if at != start => at,
            _ => hard_cut(offsets, start, budget),
        };
        ranges.push((start, cut));
        start = cut;
    }
    ranges
}

/// Python's hard split: the last character whose end is within the
/// budget, or one character where none is.
fn hard_cut(offsets: &[usize], start: usize, budget: usize) -> usize {
    let count = offsets.len() - 1;
    let over = (start + 1..=count).find(|&at| offsets[at] > budget);
    let cut = over.map_or(start, |at| at - 1);
    if cut == start { start + 1 } else { cut }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python: split_entities("aa\nbb\ncc", [bold 0+8], 6) gives
    // [("aa\nbb\n", [bold 0+6]), ("cc", [bold 0+2])].
    #[test]
    fn a_long_text_is_cut_after_the_last_line_break_that_fits() {
        let bold = MessageEntity::new("bold", 0, 8);
        let parts = split_entities("aa\nbb\ncc", &[bold], 6);
        let shown: Vec<(&str, Vec<(usize, usize)>)> = parts
            .iter()
            .map(|(text, entities)| {
                (
                    *text,
                    entities.iter().map(|e| (e.offset, e.length)).collect(),
                )
            })
            .collect();
        assert_eq!(shown, [("aa\nbb\n", vec![(0, 6)]), ("cc", vec![(0, 2)])]);
    }
}
