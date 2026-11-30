//! How a long text is cut into the parts a message sends: Python's
//! `textwrap.wrap(text, width=1000, break_long_words=True,
//! break_on_hyphens=False)`, as `VoiceMeUpSMSProvider` cuts a text longer
//! than a part.
//!
//! Lengths are counted in characters, as Python counts a text's code
//! points.

/// The white space `textwrap` replaces with spaces and cuts a text at:
/// Python's `textwrap._whitespace`.
const WHITESPACE: [char; 6] = ['\t', '\n', '\u{b}', '\u{c}', '\r', ' '];

/// The width of a tab, as Python's `str.expandtabs` reads one.
const TAB: usize = 8;

/// The lines Python's `textwrap.wrap(text, width, break_long_words=True,
/// break_on_hyphens=False)` cuts `text` into, `width` characters at most
/// each: tabs expanded, each white space a space, the text cut at its runs
/// of spaces, the spaces at a line's start (but the first's) and end left
/// out, and a word longer than a line cut where the line ends.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut chunks = chunks_of(&munged(text));
    chunks.reverse();
    let mut lines = Vec::new();
    while !chunks.is_empty() {
        let mut line: Vec<String> = Vec::new();
        let mut length = 0;
        if !lines.is_empty() && chunks.last().is_some_and(|chunk| blank(chunk)) {
            chunks.pop();
        }
        while let Some(chunk) = chunks.last() {
            let size = chunk.chars().count();
            if length + size > width {
                break;
            }
            length += size;
            line.extend(chunks.pop());
        }
        if chunks
            .last()
            .is_some_and(|chunk| chunk.chars().count() > width)
        {
            cut_long_word(&mut chunks, &mut line, width.saturating_sub(length).max(1));
        }
        if line.last().is_some_and(|chunk| blank(chunk)) {
            line.pop();
        }
        if !line.is_empty() {
            lines.push(line.concat());
        }
    }
    lines
}

/// `text` as `textwrap` reads it before cutting: Python's
/// `expandtabs()`, then each character of [`WHITESPACE`] a space.
fn munged(text: &str) -> String {
    let mut expanded = String::with_capacity(text.len());
    let mut column = 0;
    for character in text.chars() {
        match character {
            '\t' => {
                let spaces = TAB - column % TAB;
                expanded.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\n' | '\r' => {
                expanded.push(character);
                column = 0;
            }
            other => {
                expanded.push(other);
                column += 1;
            }
        }
    }
    expanded
        .chars()
        .map(|character| {
            if WHITESPACE.contains(&character) {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// The chunks `text` cuts into, as Python's `wordsep_simple_re` splits it:
/// its words and its runs of [`WHITESPACE`], in order, none empty.
fn chunks_of(text: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    for character in text.chars() {
        let spacing = WHITESPACE.contains(&character);
        match chunks.last_mut() {
            Some(last) if last.chars().all(|c| WHITESPACE.contains(&c)) == spacing => {
                last.push(character);
            }
            _ => chunks.push(character.to_string()),
        }
    }
    chunks
}

/// Python's `textwrap._handle_long_word` with `break_long_words=True`: the
/// first `room` characters of the next chunk end the line, the rest stays
/// the next chunk.
fn cut_long_word(chunks: &mut [String], line: &mut Vec<String>, room: usize) {
    let Some(chunk) = chunks.last_mut() else {
        return;
    };
    let cut = chunk
        .char_indices()
        .nth(room)
        .map_or(chunk.len(), |(at, _)| at);
    let rest = chunk.split_off(cut);
    line.push(std::mem::replace(chunk, rest));
}

/// Whether `chunk` is white space alone, as Python's `str.strip()` reads
/// it: Unicode's white space and the separators `\x1c` to `\x1f`.
fn blank(chunk: &str) -> bool {
    chunk
        .chars()
        .all(|character| character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python's `textwrap.wrap(text, width, break_long_words=True,
    /// break_on_hyphens=False)` of short texts, checked against it.
    #[test]
    fn a_text_is_cut_as_python_s_textwrap_cuts_it() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a\tb", 10), ["a       b"]);
        assert_eq!(wrap("line one\nline two", 9), ["line one", "line two"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("ab cdefghij", 4), ["ab c", "defg", "hij"]);
        assert_eq!(wrap("   ", 2), Vec::<String>::new());
        assert_eq!(wrap("  lead", 10), ["  lead"]);
        assert_eq!(wrap("well-known word", 6), ["well-k", "nown", "word"]);
    }
}
