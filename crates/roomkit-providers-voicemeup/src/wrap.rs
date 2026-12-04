//! How a long text is cut into the parts a message sends: Python's
//! `VoiceMeUpSMSProvider._split_message`. Each part keeps its window, the
//! most characters a part takes, up to the window's last line break, else
//! up to its last white space, where that leaves the part at least half of
//! the window, else all of it: joined, the parts are the text, byte for
//! byte.
//!
//! Lengths are counted in characters, as Python counts a text's code
//! points.

/// The white space a part may end with where no line break is cut at:
/// ASCII's, the line break aside, which is looked for first. Python's
/// `_WORD_BREAKS`.
const WORD_BREAKS: [char; 5] = [' ', '\t', '\r', '\u{b}', '\u{c}'];

/// The parts `text` is sent in, `width` characters at most each, that
/// join back to it: those before the last, and the last. Python's
/// `_split_message`, read as `*leading, last`.
pub(crate) fn split(text: &str, width: usize) -> (Vec<String>, String) {
    let mut leading = Vec::new();
    let mut rest = text;
    // A character past the width: what is left is longer than a part.
    while let Some((end, _)) = rest.char_indices().nth(width) {
        let (window, _) = rest.split_at(end);
        let (part, after) = rest.split_at(cut_in(window));
        leading.push(part.to_owned());
        rest = after;
    }
    (leading, rest.to_owned())
}

/// How many bytes of `window`, the most characters a part takes, the part
/// keeps: up to its last line break, else up to its last white space,
/// where that is at least half of its characters; else all, so that no
/// part is kept short and costs one more message. The break or the white
/// space ends the part. Python's `_cut_in`.
fn cut_in(window: &str) -> usize {
    let half = window.chars().count() / 2;
    let line = window.rfind('\n').map_or(0, |at| at + 1);
    if characters_before(window, line) >= half {
        return line;
    }
    // Each break is ASCII: one byte.
    let word = window.rfind(&WORD_BREAKS[..]).map_or(0, |at| at + 1);
    if characters_before(window, word) >= half {
        word
    } else {
        window.len()
    }
}

/// How many characters `window` holds before its byte `at`.
fn characters_before(window: &str, at: usize) -> usize {
    let (kept, _) = window.split_at(at);
    kept.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of `text`, once checked that they join back to it.
    fn parts(text: &str, width: usize) -> Vec<String> {
        let (mut parts, last) = split(text, width);
        parts.push(last);
        assert_eq!(parts.concat(), text);
        parts
    }

    /// Python's `_split_message`, at a width of 10 for 1000: a text of the
    /// width is one part; else each cut after the last line break, else
    /// after the last white space, that leaves half the width, else at the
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
        assert_eq!(parts("aaaa bbbbbbb", 10), ["aaaa ", "bbbbbbb"]);
        assert_eq!(parts("aaaaaaaa\tbbb", 10), ["aaaaaaaa\t", "bbb"]);
        assert_eq!(parts("word edge  xx", 10), ["word edge ", " xx"]);
        assert_eq!(parts(&" ".repeat(12), 10), [" ".repeat(10), " ".repeat(2)]);
        assert_eq!(parts("abc\r\ndefghij", 10), ["abc\r\n", "defghij"]);
    }

    /// Where neither the last line break nor the last white space leaves
    /// half the width, the part is cut at the width: no part is kept short.
    #[test]
    fn a_break_that_leaves_less_than_half_is_not_cut_at() {
        assert_eq!(parts("Hi qqqqqqqqqqqqq", 10), ["Hi qqqqqqq", "qqqqqq"]);
        assert_eq!(parts("\naaaaaaaaaaaaaaa", 10), ["\naaaaaaaaa", "aaaaaa"]);
        assert_eq!(parts("aa\nbbbbbbbbbb", 10), ["aa\nbbbbbbb", "bbb"]);
    }

    /// Half the width is counted in characters, not bytes: three accented
    /// letters and a break are four characters of ten, seven bytes; a
    /// window of five letters, a break and four accented letters is ten
    /// characters, fourteen bytes, and its break leaves six.
    #[test]
    fn half_the_width_is_counted_in_characters() {
        let window = parts("aaaaa\n\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", 10);
        assert_eq!(window, ["aaaaa\n", "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"]);
        let line = parts("\u{e9}\u{e9}\u{e9}\nbbbbbbbb", 10);
        assert_eq!(line, ["\u{e9}\u{e9}\u{e9}\nbbbbbb", "bb"]);
        let word = parts("\u{e9}\u{e9}\u{e9} bbbbbbbb", 10);
        assert_eq!(word, ["\u{e9}\u{e9}\u{e9} bbbbbb", "bb"]);
    }

    /// The white space a part ends with is ASCII's: a carriage return, a
    /// vertical tab and a form feed are cut after; a no-break space, which
    /// Unicode counts, is not.
    #[test]
    fn a_part_ends_with_ascii_white_space_only() {
        for space in ['\r', '\u{b}', '\u{c}'] {
            let text = format!("aaaaaa{space}bbbbb");
            assert_eq!(
                parts(&text, 10),
                [format!("aaaaaa{space}"), "bbbbb".to_owned()]
            );
        }
        let held = parts("aaaaaa\u{a0}bbbbb", 10);
        assert_eq!(held, ["aaaaaa\u{a0}bbb", "bb"]);
    }
}
