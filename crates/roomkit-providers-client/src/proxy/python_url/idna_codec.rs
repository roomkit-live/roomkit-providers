//! A name past ASCII as Python's IDNA codec, the `idna` package httpx2 and
//! httpx write such a name with, writes it in ASCII, or refuses it: IDNA
//! 2008's rules, as far as this client holds them.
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
//! - is already in ASCII form (`xn--`, then Punycode) and has nothing after
//!   `xn--`, ends with a hyphen, does not decode (`xn--zz`), or decodes to
//!   a label refused here (`xn--n3h`, `☃`);
//!
//! or when the name is longer than 254 characters, or than 253 once
//! written in ASCII, or one of its labels longer than 63 once written in
//! ASCII.
//!
//! The codec refuses more, which is not refused here: a character out of
//! its context (a middle dot between other letters than two `l`), and a
//! character Unicode added after Python's database (15.1 for Python 3.13),
//! written as it is or in a label in ASCII form.
//!
//! It refuses less in one case. UTS 46 checks the direction of a label
//! with the Unicode of the URL parser's data (18), the codec with Python's
//! database: four marks a later Unicode made left to right (U+1171E,
//! U+1B3A, U+1B3C, U+1B42) break that rule in a label written right to
//! left, as written or in its ASCII form (`אᬺ.example`, `xn--4db870i.ü`),
//! here alone. Such a name is refused here, where the codec writes it.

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

/// Whether the codec refuses `label`, a label past ASCII or the one a label
/// in ASCII form decodes to: it breaks a rule of every label, or holds a
/// character IDNA 2008 takes in no label, or one UTS 46 writes as another
/// or refuses.
fn refused(label: &str) -> bool {
    // UTS 46 writes a character IDNA 2008 refuses as another, or refuses
    // it: a label it writes otherwise is refused.
    let unwritten = url::quirks::domain_to_unicode(label) != label;
    breaks_a_rule(label) || label.chars().any(never_taken) || unwritten
}

/// The prefix of a label in ASCII form, whose Punycode follows.
const IN_ASCII_FORM: &str = "xn--";

/// What `label`, in ASCII form (`xn--`, then Punycode), decodes to, as the
/// codec decodes it; none where it refuses it: nothing follows `xn--`, a
/// hyphen ends it, or its Punycode does not decode. Punycode writes
/// letters, digits and hyphens alone: a label that holds another sign is
/// refused here, before the URL parser's codec would percent-decode it
/// (`xn--td%61` as `xn--tda`).
fn decoded(label: &str) -> Option<String> {
    let punycode = label.strip_prefix(IN_ASCII_FORM)?;
    let of_punycode = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if punycode.is_empty() || punycode.ends_with('-') || !punycode.chars().all(of_punycode) {
        return None;
    }
    // Python's Punycode codec parts what it copies from what it decodes at
    // the last hyphen, one with nothing before it too (`xn---tda`, `ü`);
    // RFC 3492, which the URL parser's codec follows, reads that one as a
    // digit, and refuses it.
    let after_a_lone_hyphen = punycode
        .strip_prefix('-')
        .filter(|rest| !rest.contains('-'));
    let label = after_a_lone_hyphen
        .map_or_else(|| label.to_owned(), |rest| format!("{IN_ASCII_FORM}{rest}"));
    // The URL parser's codec writes no label for one it does not decode.
    let decoded = url::quirks::domain_to_unicode(&label);
    (!decoded.is_empty()).then_some(decoded)
}

/// `label` as the codec writes it in ASCII; none when it refuses it. A
/// label already in ASCII form (`xn--`) is written as it is once it decodes
/// to a label the codec takes, as the codec decodes one.
fn written(label: &str) -> Option<String> {
    let ascii = if !label.is_ascii() {
        (!refused(label)).then(|| url::quirks::domain_to_ascii(label))
    } else if label.starts_with(IN_ASCII_FORM) {
        let taken = decoded(label).is_some_and(|decoded| !refused(&decoded));
        taken.then(|| label.to_owned())
    } else {
        (!breaks_a_rule(label)).then(|| label.to_owned())
    }?;
    (ascii.len() <= LONGEST_LABEL).then_some(ascii)
}

/// `name` as Python's IDNA codec writes it in ASCII
/// (`idna.encode(name.lower())`), which httpx2 and httpx ask it to for a
/// name past ASCII: in lower case, each label on its own, one past ASCII in
/// its ASCII form (`xn--`), the dots between them `.`, a dot at its end
/// kept. None where the codec refuses it, as far as this client holds its
/// rules: the crate's README says which it does not hold.
///
/// Any name is taken, and one in ASCII is held to the codec's rules too:
/// `a_b.example` is refused here, which httpx writes, as it asks the codec
/// only for a name past ASCII.
///
/// ```
/// use roomkit_providers_client::idna_encoded;
///
/// let rooted = idna_encoded("B\u{fc}cher.example.");
/// assert_eq!(rooted.as_deref(), Some("xn--bcher-kva.example."));
/// let right_to_left = idna_encoded("1a.\u{5e9}\u{5dc}\u{5d5}\u{5dd}.example");
/// assert_eq!(right_to_left.as_deref(), Some("1a.xn--9dbne9b.example"));
/// assert_eq!(idna_encoded("\u{2603}.example"), None);
/// assert_eq!(idna_encoded("a_b.example"), None);
/// ```
#[must_use]
pub fn idna_encoded(name: &str) -> Option<String> {
    let name = name.to_lowercase();
    if name.chars().count() > LONGEST_NAME {
        return None;
    }
    let mut labels: Vec<&str> = name.split(DOTS).collect();
    // A dot at the end parts no label.
    let rooted = labels.len() > 1 && labels.last() == Some(&"");
    if rooted {
        labels.pop();
    }
    let ascii: Vec<String> = labels.into_iter().map(written).collect::<Option<_>>()?;
    let mut encoded = ascii.join(".");
    if encoded.len() > LONGEST_WRITTEN {
        return None;
    }
    if rooted {
        encoded.push('.');
    }
    Some(encoded)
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

#[cfg(test)]
mod tests {
    use super::idna_encoded;

    // The lengths the codec holds a name to, each at its limit and past it:
    // the name once written in ASCII (253, its dot at the end aside), a
    // label past ASCII once written in its ASCII form (63), a label in
    // ASCII (63). Python's verdicts: httpx 0.29's `encode_host`, idna 3.18.
    #[test]
    fn a_name_is_written_to_the_codec_s_lengths_and_refused_past_them() {
        let a63 = "a".repeat(63);
        let name = |last: usize| format!("\u{fc}.{a63}.{a63}.{a63}.{}", "a".repeat(last));
        let written = |last: usize| format!("xn--tda.{a63}.{a63}.{a63}.{}", "a".repeat(last));
        let label = |before: usize| format!("{}\u{fc}.example", "a".repeat(before));
        let cases = [
            (name(53), Some(written(53))),
            (name(54), None),
            (format!("{}.", name(53)), Some(format!("{}.", written(53)))),
            (format!("{}.", name(54)), None),
            (
                label(55),
                Some(format!("xn--{}-8yf.example", "a".repeat(55))),
            ),
            (label(56), None),
            (
                format!("\u{fc}.{}", "b".repeat(63)),
                Some(format!("xn--tda.{}", "b".repeat(63))),
            ),
            (format!("\u{fc}.{}", "b".repeat(64)), None),
        ];
        for (host, encoded) in cases {
            assert_eq!(idna_encoded(&host), encoded, "{host}");
        }
    }

    // A label already in ASCII form (`xn--`), decoded and held to the rules
    // of a label past ASCII, as the codec holds it. Python's verdicts:
    // httpx2 2.17.1's `encode_host`, idna 3.18.
    #[test]
    fn a_label_in_ascii_form_is_written_as_it_is_when_it_decodes_to_a_label_the_codec_takes() {
        let cases = [
            ("XN--TDA.\u{fc}", Some("xn--tda.xn--tda")),
            ("\u{fc}.xn--bcher-kva.", Some("xn--tda.xn--bcher-kva.")),
            ("\u{fc}.xn--9dbne9b", Some("xn--tda.xn--9dbne9b")),
            ("xn---tda.\u{fc}", Some("xn---tda.xn--tda")),
            // A snowman, a pile of poo, U+0082: no label takes them.
            ("xn--n3h.\u{fc}", None),
            ("xn--ls8h.\u{fc}", None),
            ("xn--abc.\u{fc}", None),
            // Punycode that does not decode, none, a hyphen at its end.
            ("xn--zz.\u{fc}", None),
            ("\u{fc}.xn--", None),
            ("xn--a-.\u{fc}", None),
            // A sign Punycode does not write.
            ("xn--td%61.\u{fc}", None),
            ("xn--tda_.\u{fc}", None),
        ];
        for (host, encoded) in cases {
            assert_eq!(idna_encoded(host).as_deref(), encoded, "{host}");
        }
    }
}
