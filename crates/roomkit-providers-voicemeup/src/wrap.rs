//! How a long text is cut into the parts a message sends: Python's
//! `VoiceMeUpSMSProvider._split_message`. Each part keeps its window, the
//! most characters a part takes, up to the window's last line break where
//! that is at least half of it, else up to its last white space, else all
//! of it: joined, the parts are the text, byte for byte.
//!
//! Lengths are counted in characters, as Python counts a text's code
//! points.

/// The white space a part may end with where no line break is cut at:
/// ASCII's, as Python's `_WORD_BREAKS`.
const WORD_BREAKS: [char; 6] = [' ', '\t', '\n', '\r', '\u{b}', '\u{c}'];

/// The parts `text` is sent in, `width` characters at most each, that
/// join back to it: Python's `_split_message`.
pub(crate) fn split(text: &str, width: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    // A character past the width: what is left is longer than a part.
    while let Some((end, _)) = rest.char_indices().nth(width) {
        let (window, _) = rest.split_at(end);
        let (part, after) = rest.split_at(cut_in(window));
        parts.push(part.to_owned());
        rest = after;
    }
    parts.push(rest.to_owned());
    parts
}

/// How many bytes of `window`, the most characters a part takes, the part
/// keeps: up to its last line break, where that is at least half of its
/// characters; else up to its last white space; else all. The break or the
/// white space ends the part. Python's `_cut_in`.
fn cut_in(window: &str) -> usize {
    let line = window.rfind('\n').map_or(0, |at| at + 1);
    let (kept, _) = window.split_at(line);
    if kept.chars().count() >= window.chars().count() / 2 {
        return line;
    }
    // Each break is ASCII: one byte.
    window
        .rfind(&WORD_BREAKS[..])
        .map_or(window.len(), |at| at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of `text`, once checked that they join back to it.
    fn parts(text: &str, width: usize) -> Vec<String> {
        let parts = split(text, width);
        assert_eq!(parts.concat(), text);
        parts
    }

    /// Python's `_split_message`, at a width of 10 for 1000: a text of the
    /// width is one part; else each cut after the last line break that
    /// leaves half the width, else after the last white space, else at the
    /// width, in characters.
    #[test]
    fn a_text_is_cut_as_python_cuts_it() {
        assert_eq!(parts("w w w w w ", 10), ["w w w w w "]);
        let long = parts(&"x".repeat(25), 10);
        assert_eq!(long, ["x".repeat(10), "x".repeat(10), "x".repeat(5)]);
        let wide = parts(&"\u{ea}".repeat(15), 10);
        assert_eq!(wide, ["\u{ea}".repeat(10), "\u{ea}".repeat(5)]);
        assert_eq!(parts("aaaa\nbbbbbbbb", 10), ["aaaa\n", "bbbbbbbb"]);
        assert_eq!(parts("aaa\n\nbbbbbbbb", 10), ["aaa\n\n", "bbbbbbbb"]);
        assert_eq!(parts("a\nbb cc dd ee", 10), ["a\nbb cc ", "dd ee"]);
        assert_eq!(parts("aaaaaaaa\tbbb", 10), ["aaaaaaaa\t", "bbb"]);
        assert_eq!(parts("word edge  xx", 10), ["word edge ", " xx"]);
        assert_eq!(parts(&" ".repeat(12), 10), [" ".repeat(10), " ".repeat(2)]);
        assert_eq!(parts("abc\r\ndefghij", 10), ["abc\r\n", "defghij"]);
    }
}
