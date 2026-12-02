//! The numbers Discord's requests name: an id read as Python reads it, and
//! the nonce a message is sent with.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher as _;
use std::sync::atomic::{AtomicU64, Ordering};

/// The Discord id `text` writes, in its digits: ASCII digits whose value
/// fits in 64 bits, as Discord's ids do; `None` for anything else, a sign,
/// a blank, a separator or another script's digits, which Python's `int`
/// would read (Python's `_snowflake`).
pub(crate) fn snowflake(text: &str) -> Option<String> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().map(|id| id.to_string())
}

/// The integer Python's `int(text)` reads, in its digits: blanks around
/// it, a sign, and underscores between two digits taken, as Python takes
/// them; `None` where Python raises `ValueError`. Another script's digits,
/// which Python also reads, are refused here.
pub(crate) fn python_int(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let grouped = !digits.starts_with('_') && !digits.ends_with('_') && !digits.contains("__");
    let read = digits
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'_');
    if digits.is_empty() || !grouped || !read {
        return None;
    }
    let plain: String = digits.chars().filter(|c| *c != '_').collect();
    let value = plain.trim_start_matches('0');
    Some(match value {
        "" => "0".to_owned(),
        value if negative => format!("-{value}"),
        value => value.to_owned(),
    })
}

/// A nonce a message is sent with, as discord.py draws one
/// (`secrets.randbits(64)`, in its decimal digits): the hash of a counter
/// under keys the process draws from the system, which no message can
/// foresee. Discord sends a message once for one nonce.
pub(crate) fn nonce() -> String {
    static DRAWN: AtomicU64 = AtomicU64::new(0);
    let drawn = DRAWN.fetch_add(1, Ordering::Relaxed);
    RandomState::new().hash_one(drawn).to_string()
}

#[cfg(test)]
mod tests {
    use super::{nonce, python_int, snowflake};

    #[test]
    fn a_snowflake_is_ascii_digits_within_64_bits() {
        assert_eq!(snowflake("0042").as_deref(), Some("42"));
        assert_eq!(
            snowflake("18446744073709551615").as_deref(),
            Some("18446744073709551615")
        );
        for refused in [
            "",
            "+1",
            "-1",
            " 1",
            "1.0",
            "18446744073709551616",
            "\u{661}",
        ] {
            assert_eq!(snowflake(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn an_int_is_read_as_python_reads_it() {
        let read = [
            (" 12 ", "12"),
            ("+12", "12"),
            ("-12", "-12"),
            ("1_000", "1000"),
            ("007", "7"),
            ("-0", "0"),
        ];
        for (text, value) in read {
            assert_eq!(python_int(text).as_deref(), Some(value), "{text:?}");
        }
        for refused in ["", "general", "1__0", "_1", "1_", "+-1", "1.0", "<#1>"] {
            assert_eq!(python_int(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_nonce_is_digits_of_64_bits_drawn_anew() {
        let (first, second) = (nonce(), nonce());
        assert!(first.parse::<u64>().is_ok(), "{first}");
        assert_ne!(first, second);
    }
}
