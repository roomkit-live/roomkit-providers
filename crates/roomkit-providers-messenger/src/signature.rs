//! Messenger's webhook signature, as Python's
//! `FacebookMessengerProvider.verify_signature` checks it: `sha256=` then
//! the HMAC-SHA256 of the body, keyed by the app secret, in hexadecimal.

use ring::hmac;
use roomkit::RoomKitError;

/// The prefix of a signature Facebook writes.
const PREFIX: &str = "sha256=";

/// Whether `signature`, a webhook's `X-Hub-Signature-256`, signs `payload`,
/// its raw body, with `secret`. A signature without the prefix is `false`;
/// the digest after it must be the HMAC-SHA256 in lower-case hexadecimal,
/// as Python's `hexdigest` writes it, any other writing verifying nothing;
/// its bytes are checked against the body's HMAC by `ring`, in constant
/// time.
///
/// # Errors
///
/// A digest with a character beyond ASCII: Python's `TypeError` (its
/// `hmac.compare_digest` compares no such text), in its words.
pub(crate) fn verify_messenger_signature(
    payload: &[u8],
    signature: &str,
    secret: &str,
) -> Result<bool, RoomKitError> {
    let Some(digest) = signature.strip_prefix(PREFIX) else {
        return Ok(false);
    };
    if !digest.is_ascii() {
        return Err(RoomKitError::Type(
            "comparing strings with non-ASCII characters is not supported".to_owned(),
        ));
    }
    let Some(tag) = lower_hex(digest) else {
        return Ok(false);
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    Ok(hmac::verify(&key, payload, &tag).is_ok())
}

/// The bytes `written`, lower-case hexadecimal, writes; none for any other
/// writing.
fn lower_hex(written: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let bytes = written.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[high, low]| Some(digit(high)? << 4 | digit(low)?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hexadecimal_is_read_in_lower_case_alone() {
        assert_eq!(lower_hex("00ff7a"), Some(vec![0x00, 0xff, 0x7a]));
        assert_eq!(lower_hex("00FF"), None);
        assert_eq!(lower_hex("0"), None);
        assert_eq!(lower_hex("zz"), None);
        assert_eq!(lower_hex(""), Some(Vec::new()));
    }
}
