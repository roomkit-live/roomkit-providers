//! What Python's `str` methods say of a character, which the conversion
//! reads as telegramify-markdown does: `isspace`, `isdigit`, `isalnum`,
//! `isdecimal`, and `strip()` with no argument.
//!
//! Python reads them from its Unicode database (15.1 for Python 3.13). The
//! letters and numbers are its general categories, which
//! `unicode-properties` gives; the two sets no category gives are written
//! here as Python 3.13 lists them. A character Unicode added or moved
//! between the two databases' versions may be read otherwise.

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

/// The characters Python's `str.isspace` holds: those of the
/// bidirectional classes WS, B and S, and the space separators.
const SPACES: &[(char, char)] = &[
    ('\u{9}', '\u{d}'),
    ('\u{1c}', '\u{20}'),
    ('\u{85}', '\u{85}'),
    ('\u{a0}', '\u{a0}'),
    ('\u{1680}', '\u{1680}'),
    ('\u{2000}', '\u{200a}'),
    ('\u{2028}', '\u{2029}'),
    ('\u{202f}', '\u{202f}'),
    ('\u{205f}', '\u{205f}'),
    ('\u{3000}', '\u{3000}'),
];

/// The characters Python's `str.isdigit` holds beyond the decimal digits:
/// those whose numeric type is Digit (superscripts, subscripts, circled
/// digits).
const OTHER_DIGITS: &[(char, char)] = &[
    ('\u{b2}', '\u{b3}'),
    ('\u{b9}', '\u{b9}'),
    ('\u{1369}', '\u{1371}'),
    ('\u{19da}', '\u{19da}'),
    ('\u{2070}', '\u{2070}'),
    ('\u{2074}', '\u{2079}'),
    ('\u{2080}', '\u{2089}'),
    ('\u{2460}', '\u{2468}'),
    ('\u{2474}', '\u{247c}'),
    ('\u{2488}', '\u{2490}'),
    ('\u{24ea}', '\u{24ea}'),
    ('\u{24f5}', '\u{24fd}'),
    ('\u{24ff}', '\u{24ff}'),
    ('\u{2776}', '\u{277e}'),
    ('\u{2780}', '\u{2788}'),
    ('\u{278a}', '\u{2792}'),
    ('\u{10a40}', '\u{10a43}'),
    ('\u{10e60}', '\u{10e68}'),
    ('\u{11052}', '\u{1105a}'),
    ('\u{1f100}', '\u{1f10a}'),
];

fn within(c: char, ranges: &[(char, char)]) -> bool {
    ranges.iter().any(|&(low, high)| (low..=high).contains(&c))
}

/// Python's `str.isspace` of one character.
pub(crate) fn is_space(c: char) -> bool {
    within(c, SPACES)
}

/// Python's `str.isdecimal` of one character: a decimal digit (Nd).
pub(crate) fn is_decimal(c: char) -> bool {
    c.general_category() == unicode_properties::GeneralCategory::DecimalNumber
}

/// Python's `str.isdigit` of one character.
pub(crate) fn is_digit(c: char) -> bool {
    is_decimal(c) || within(c, OTHER_DIGITS)
}

/// Python's `str.isalnum` of one character: a letter or a number.
pub(crate) fn is_alnum(c: char) -> bool {
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
    )
}

/// Python's `str.isdigit` of a whole text: not empty, every character a
/// digit.
pub(crate) fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_digit)
}

/// Python's `str.strip()`: the text without the whitespace at its ends.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Python's `str.lstrip()`.
pub(crate) fn lstrip(text: &str) -> &str {
    text.trim_start_matches(is_space)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python 3.13: U+001C and U+3000 are spaces to str.isspace, which
    // Rust's char::is_whitespace denies for the first; U+200B is no
    // space in either.
    #[test]
    fn whitespace_is_python_s() {
        assert!(is_space('\u{1c}'));
        assert!(is_space('\u{3000}'));
        assert!(!is_space('\u{200b}'));
        assert_eq!(strip("\u{1f} a\u{85}"), "a");
    }

    // Python: U+00B2 (superscript two) is a digit and no decimal; U+00BD
    // (one half) is neither, though both are numbers to str.isalnum.
    #[test]
    fn digits_are_python_s() {
        assert!(is_digit('\u{b2}') && !is_decimal('\u{b2}'));
        assert!(!is_digit('\u{bd}') && is_alnum('\u{bd}'));
        assert!(all_digits("0123") && !all_digits("") && !all_digits("1a"));
    }
}
