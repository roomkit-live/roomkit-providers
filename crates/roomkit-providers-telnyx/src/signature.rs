//! Telnyx's webhook signature, as Python's `verify_telnyx_signature`
//! checks it: the Ed25519 signature of the timestamp, a `|` and the body,
//! by Telnyx's public key, and the timestamp within a window of the clock.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};

/// Whether `signature`, a webhook's `Telnyx-Signature-Ed25519`, signs
/// `payload`, its raw body, sent at `timestamp`, its `Telnyx-Timestamp`,
/// with `public_key`, in base64: Python's `verify_telnyx_signature`. `false`
/// without a timestamp, for a timestamp Python's `int()` does not read, for
/// one more than `tolerance_seconds` from `now` (seconds since 1970), and
/// for a signature or a key that does not decode or verify.
///
/// The signed text is the timestamp as written, a `|`, then the body.
pub(crate) fn verify_telnyx_signature(
    payload: &[u8],
    signature: &str,
    timestamp: Option<&str>,
    public_key: &str,
    tolerance_seconds: u64,
    now: f64,
) -> bool {
    let Some(timestamp) = timestamp.filter(|timestamp| !timestamp.is_empty()) else {
        return false;
    };
    let Some(seconds) = seconds_of(timestamp) else {
        return false;
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "Python compares the clock, a float, with the integer read"
    )]
    let skew = (now - seconds as f64).abs();
    #[expect(
        clippy::cast_precision_loss,
        reason = "the window, seconds, compared as Python compares it"
    )]
    if skew > tolerance_seconds as f64 {
        return false;
    }
    let (Some(signature), Some(public_key)) = (decoded(signature), decoded(public_key)) else {
        return false;
    };
    let mut signed = format!("{timestamp}|").into_bytes();
    signed.extend_from_slice(payload);
    let key = UnparsedPublicKey::new(&ED25519, public_key);
    key.verify(&signed, &signature).is_ok()
}

/// The seconds `timestamp` names, as Python's `int()` reads a text: ASCII
/// digits, a sign before them, single underscores between them and white
/// space around; `None` for any other text (a fraction, a date, digits of
/// another script, which Python's `int()` reads and this does not). The
/// decision on a stricter reading changes this function alone (RMK-2284).
fn seconds_of(timestamp: &str) -> Option<i64> {
    let space =
        |character: char| character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character);
    let text = timestamp.trim_matches(space);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let mut groups = digits.split('_');
    let grouped =
        groups.all(|group| !group.is_empty() && group.bytes().all(|byte| byte.is_ascii_digit()));
    if !grouped {
        return None;
    }
    let digits = digits.bytes().filter(u8::is_ascii_digit);
    let value = digits.fold(0_i64, |value, digit| {
        value
            .saturating_mul(10)
            .saturating_add(i64::from(digit - b'0'))
    });
    Some(if negative { -value } else { value })
}

/// The bytes `written` decodes to, as Python's `base64.b64decode` reads it
/// by default: each character outside the standard alphabet and its
/// padding left out, then the rest decoded, its padding required; `None`
/// where that fails. The decision on a stricter reading changes this
/// function alone (RMK-2284).
fn decoded(written: &str) -> Option<Vec<u8>> {
    let kept: String = written
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '/' | '=')
        })
        .collect();
    STANDARD.decode(kept).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python's `int()` of a timestamp: what it reads, and what it does
    /// not.
    #[test]
    fn a_timestamp_is_read_as_python_s_int_reads_it() {
        let read = |text: &str| seconds_of(text);
        assert_eq!(read("1767225600"), Some(1_767_225_600));
        assert_eq!(read(" 1767225600 "), Some(1_767_225_600));
        assert_eq!(read("+1767225600"), Some(1_767_225_600));
        assert_eq!(read("1_767_225_600"), Some(1_767_225_600));
        assert_eq!(read("-5"), Some(-5));
        assert_eq!(read("1767225600.0"), None);
        assert_eq!(read("1__767"), None);
        assert_eq!(read("_1767"), None);
        assert_eq!(read(""), None);
    }
}
