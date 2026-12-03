//! An IRI written as a URI, as websockets writes a relay's URL or a proxy
//! that is no ASCII: the host with Python's codec `idna` (IDNA 2003), the
//! path and the query with `quote`.
//!
//! IDNA 2003's nameprep is taken as UTS 46 with transitional processing:
//! the deviations mapped as IDNA 2003 maps them (a sharp s to `ss`, a final
//! sigma to a sigma, a joiner to nothing), the rest left to the `idna`
//! crate. The labels are split and their lengths checked as Python's codec
//! splits and checks them, in its words.

use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};

/// What Python's codec says of a label of no octet or of more than 63.
const EMPTY_OR_TOO_LONG: &str = "label empty or too long";

/// The dots that end a label of a name that is no ASCII: Python's `dots`.
const DOTS: [char; 4] = ['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'];

/// `text` with each byte of its UTF-8 written `%XX`, but the unreserved
/// ones and those of `safe`: Python's `quote(text, safe)`.
pub(crate) fn quoted(text: &str, safe: &str) -> String {
    let mut written = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || b"_.-~".contains(&byte)
            || safe.as_bytes().contains(&byte)
        {
            written.push(char::from(byte));
        } else {
            written.push('%');
            for digit in [byte >> 4, byte & 0x0f] {
                let digit = char::from_digit(u32::from(digit), 16).unwrap_or('0');
                written.push(digit.to_ascii_uppercase());
            }
        }
    }
    written
}

/// `host` as Python's `host.encode("idna")` writes it: a name in ASCII as
/// it is, any other label by label, a trailing dot kept.
///
/// # Errors
///
/// Python's words of a label it does not write: `label empty or too
/// long`, or `label too long` for the last label of a name in ASCII; words
/// of its own for a label UTS 46 refuses.
pub(crate) fn idna(host: &str) -> Result<String, String> {
    if host.is_ascii() {
        return in_ascii(host);
    }
    let mut labels: Vec<&str> = host.split(DOTS).collect();
    let trailing_dot = labels.last().is_some_and(|label| label.is_empty());
    if trailing_dot {
        labels.pop();
    }
    let labels = labels.into_iter().map(label_written);
    let mut written = labels.collect::<Result<Vec<_>, _>>()?.join(".");
    if trailing_dot {
        written.push('.');
    }
    Ok(written)
}

/// A name in ASCII as Python's codec checks it: each label but the last of
/// 1 to 63 octets, the last of 63 at most.
fn in_ascii(host: &str) -> Result<String, String> {
    let labels: Vec<&str> = host.split('.').collect();
    if let Some((last, others)) = labels.split_last() {
        if others.iter().any(|label| !(1..64).contains(&label.len())) {
            return Err(EMPTY_OR_TOO_LONG.to_owned());
        }
        if last.len() >= 64 {
            return Err("label too long".to_owned());
        }
    }
    Ok(host.to_owned())
}

/// One label as Python's `ToASCII` writes it: as it is in ASCII, else
/// mapped and, where it is still no ASCII, in punycode after `xn--`; of 1
/// to 63 octets either way.
fn label_written(label: &str) -> Result<String, String> {
    let written = if label.is_ascii() {
        label.to_owned()
    } else {
        let mapped = transitional(label);
        let ascii = Uts46::new().to_ascii(
            mapped.as_bytes(),
            AsciiDenyList::EMPTY,
            Hyphens::Allow,
            DnsLength::Ignore,
        );
        let refused = || format!("label {label:?} is not valid in IDNA");
        ascii.map_err(|_| refused())?.into_owned()
    };
    if (1..64).contains(&written.len()) {
        Ok(written)
    } else {
        Err(EMPTY_OR_TOO_LONG.to_owned())
    }
}

/// `label` with UTS 46's deviations mapped as its transitional processing
/// maps them, as IDNA 2003 does.
fn transitional(label: &str) -> String {
    let mut mapped = String::with_capacity(label.len());
    for c in label.chars() {
        match c {
            '\u{df}' | '\u{1e9e}' => mapped.push_str("ss"),
            '\u{3c2}' => mapped.push('\u{3c3}'),
            '\u{200c}' | '\u{200d}' => {}
            _ => mapped.push(c),
        }
    }
    mapped
}
