//! Telnyx's webhook signature, as Python's `verify_telnyx_signature`
//! checks it: the Ed25519 signature of the timestamp, a `|` and the body,
//! by Telnyx's public key, and the timestamp within a window of the clock.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};

/// Whether `signature`, a webhook's `Telnyx-Signature-Ed25519`, signs
/// `payload`, its raw body, sent at `timestamp`, its `Telnyx-Timestamp`,
/// with `public_key`, in base64: Python's `verify_telnyx_signature`. `false`
/// without a timestamp, for a timestamp that is not ASCII digits alone, for
/// one more than `tolerance_seconds` from `now` (seconds since 1970), and
/// for a signature or a key that is not canonical base64 or does not
/// verify.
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

/// The seconds `timestamp` names: ASCII digits alone, as Telnyx writes
/// them. Python's `int()` reads more (white space around, a sign,
/// underscores between digits, the digits of every script), which this
/// refuses (HITL 8ab11c41, RMK-2284).
fn seconds_of(timestamp: &str) -> Option<i64> {
    if timestamp.is_empty() || !timestamp.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    timestamp.parse().ok()
}

/// The bytes `written` decodes to, as canonical base64, its padding
/// required; `None` for any other writing. Python's `base64.b64decode`
/// leaves out the characters outside its alphabet before decoding, which
/// this refuses (HITL 8ab11c41, RMK-2284).
fn decoded(written: &str) -> Option<Vec<u8>> {
    STANDARD.decode(written).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A timestamp of ASCII digits alone is read; any other writing Python's
    /// `int()` reads is not (HITL 8ab11c41).
    #[test]
    fn a_timestamp_is_read_of_ascii_digits_alone() {
        assert_eq!(seconds_of("1767225600"), Some(1_767_225_600));
        assert_eq!(seconds_of("01767225600"), Some(1_767_225_600));
        for refused in [
            " 1767225600 ",
            "+1767225600",
            "1_767_225_600",
            "-5",
            "1767225600.0",
            "",
        ] {
            assert_eq!(seconds_of(refused), None, "{refused:?}");
        }
    }

    /// A signature is canonical base64: characters outside its alphabet are
    /// refused, not left out (HITL 8ab11c41).
    #[test]
    fn a_signature_is_read_as_canonical_base64() {
        assert_eq!(decoded("aGk="), Some(b"hi".to_vec()));
        assert_eq!(decoded("aG!k="), None);
        assert_eq!(decoded("aGk"), None);
    }
}
