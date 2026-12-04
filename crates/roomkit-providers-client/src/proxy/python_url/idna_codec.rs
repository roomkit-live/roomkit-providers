//! What Python's IDNA codec, the `idna` package httpx2 writes a name past
//! ASCII with, refuses of a name: IDNA 2008's rules, as far as this client
//! holds them.
//!
//! A name is refused here when one of its labels, between dots (`.`, `。`,
//! `．`, `｡`):
//!
//! - is empty, starts or ends with a hyphen, or has hyphens in its third
//!   and fourth places;
//! - holds an ASCII sign other than a letter, a digit or a hyphen;
//! - holds a character IDNA 2008 takes in no label: one whose general
//!   category is none of a letter, a decimal digit or a mark, but for
//!   twelve it names; an old Hangul jamo, a combining mark for symbols, a
//!   musical symbol, and ten it names;
//! - holds one UTS 46, the URL parser's codec, writes as another or refuses
//!   (a full-width letter, a character Unicode does not assign);
//!
//! or when the name is longer than 254 characters, or than 253 once
//! written in ASCII, or one of its labels longer than 63 once written in
//! ASCII.
//!
//! The codec refuses more, which is not refused here: a character out of
//! its context (a middle dot between other letters than two `l`), a label
//! already in ASCII form (`xn--`) that does not decode, a character Unicode
//! added after Python's database (15.1 for Python 3.13).
//!
//! It refuses less in one case. UTS 46 checks the direction of a label
//! with the Unicode of the URL parser's data (18), the codec with Python's
//! database: four marks a later Unicode made left to right (U+1171E,
//! U+1B3A, U+1B3C, U+1B42) break that rule in a label written right to
//! left (`אᬺ.example`) here alone. Such a name is refused here, where the
//! codec writes it.

use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// The signs the codec parts a name at.
const DOTS: [char; 4] = ['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'];

/// The most characters of a name the codec writes, a dot at its end among
/// them.
const LONGEST_NAME: usize = 254;

/// The most characters of a name the codec writes, in ASCII and without a
/// dot at its end.
const LONGEST_WRITTEN: usize = 253;

/// The most characters of a label in ASCII.
const LONGEST_LABEL: usize = 63;

/// The characters IDNA 2008 takes in a label though their category is none
/// of a letter, a decimal digit or a mark (RFC 5892, 2.5, 2.6 and 2.8): the
/// hyphen, the joiners, and signs of the scripts that write them.
const TAKEN_BEYOND_LETTERS: [char; 12] = [
    '-', '\u{b7}', '\u{375}', '\u{5f3}', '\u{5f4}', '\u{6fd}', '\u{6fe}', '\u{f0b}', '\u{200c}',
    '\u{200d}', '\u{3007}', '\u{30fb}',
];

/// The characters IDNA 2008 takes in no label whatever their category
/// (RFC 5892, 2.4, 2.6 and 2.9): ten it names, the old Hangul jamo, the
/// combining marks for symbols and the musical symbols.
const NEVER_TAKEN: [(char, char); 10] = [
    ('\u{640}', '\u{640}'),
    ('\u{7fa}', '\u{7fa}'),
    ('\u{1100}', '\u{11ff}'),
    ('\u{20d0}', '\u{20ff}'),
    ('\u{302e}', '\u{302f}'),
    ('\u{3031}', '\u{3035}'),
    ('\u{303b}', '\u{303b}'),
    ('\u{a960}', '\u{a97f}'),
    ('\u{d7b0}', '\u{d7ff}'),
    ('\u{1d100}', '\u{1d24f}'),
];

/// Whether `label` breaks a rule the codec holds every label to: it is
/// empty, starts or ends with a hyphen, has hyphens in its third and fourth
/// places, or holds an ASCII sign other than a lower-case letter, a digit
/// or a hyphen.
fn breaks_a_rule(label: &str) -> bool {
    let of_a_label = |c: char| !c.is_ascii() || c.is_ascii_lowercase() || c.is_ascii_digit();
    let hyphens = label.chars().skip(2).take(2).eq(['-', '-']);
    let ends = label.starts_with('-') || label.ends_with('-');
    let signs = !label.chars().all(|c| of_a_label(c) || c == '-');
    label.is_empty() || hyphens || ends || signs
}

/// Whether IDNA 2008 takes `c` in no label: one it never takes, or one
/// whose category is none of a letter, a decimal digit or a mark, which it
/// does not name.
fn never_taken(c: char) -> bool {
    let within = |&(low, high): &(char, char)| (low..=high).contains(&c);
    if NEVER_TAKEN.iter().any(within) {
        return true;
    }
    let letter_digit_or_mark = matches!(
        c.general_category(),
        GeneralCategory::LowercaseLetter
            | GeneralCategory::UppercaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter
            | GeneralCategory::DecimalNumber
            | GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
    );
    !letter_digit_or_mark && !TAKEN_BEYOND_LETTERS.contains(&c)
}

/// The length the codec writes `label` in, in ASCII; none when it refuses
/// it. A label already in ASCII form (`xn--`) is taken as written.
fn written_length(label: &str) -> Option<usize> {
    if label.is_ascii() {
        let refused = !label.starts_with("xn--") && breaks_a_rule(label);
        return (!refused && label.len() <= LONGEST_LABEL).then_some(label.len());
    }
    // UTS 46 writes a character IDNA 2008 refuses as another, or refuses
    // it: a label it writes otherwise is refused.
    let unwritten = url::quirks::domain_to_unicode(label) != label;
    if breaks_a_rule(label) || label.chars().any(never_taken) || unwritten {
        return None;
    }
    let length = url::quirks::domain_to_ascii(label).len();
    (length <= LONGEST_LABEL).then_some(length)
}

/// Whether the codec refuses to write `name`, a name past ASCII, as httpx2
/// asks it to: in lower case, as Python writes it.
pub(super) fn encode_refuses(name: &str) -> bool {
    let name = name.to_lowercase();
    if name.chars().count() > LONGEST_NAME {
        return true;
    }
    let mut labels: Vec<&str> = name.split(DOTS).collect();
    // A dot at the end parts no label.
    if labels.len() > 1 && labels.last() == Some(&"") {
        labels.pop();
    }
    let mut written = labels.len().saturating_sub(1);
    for label in labels {
        let Some(length) = written_length(label) else {
            return true;
        };
        written += length;
    }
    written > LONGEST_WRITTEN
}

/// Whether the codec refuses to read `host` back, as httpx2's `URL.host`
/// asks it to for a host that holds `xn--` (`idna.decode(host,
/// display=True)`): a label in ASCII form (`xn--`) that does not decode is
/// kept as written, any other label is held to the rules of every label.
pub(super) fn decode_refuses(host: &str) -> bool {
    if host.chars().count() > LONGEST_NAME {
        return true;
    }
    let mut labels: Vec<&str> = host.split(DOTS).collect();
    // A dot at the end parts no label.
    if labels.len() > 1 && labels.last() == Some(&"") {
        labels.pop();
    }
    let in_ascii_form = |label: &str| label.to_ascii_lowercase().starts_with("xn--");
    let refused = |label: &str| !in_ascii_form(label) && breaks_a_rule(label);
    labels.into_iter().any(refused)
}
