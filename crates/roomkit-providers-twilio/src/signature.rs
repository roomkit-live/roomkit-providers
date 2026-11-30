//! Twilio's webhook signature, as Python's `verify_twilio_signature` checks
//! it: the HMAC-SHA1 of the URL Twilio called and the parameters of the
//! body, keyed by the account's auth token, in base64.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::hmac;
use roomkit::RoomKitError;

/// Whether `signature`, a webhook's `X-Twilio-Signature`, signs `payload`,
/// its raw body, sent to `url`, with `auth_token`: Python's
/// `verify_twilio_signature(payload, signature, auth_token=..., url=...)`.
/// `false` without a URL or a signature, and for a body that is no UTF-8.
///
/// The signature is compared as Python's `hmac.compare_digest` compares
/// texts, in constant time: it is read as canonical base64, any other
/// writing verifying nothing, and its bytes are checked against the
/// signed text's HMAC by `ring`.
///
/// # Errors
///
/// A signature with a character beyond ASCII, once the body is read:
/// Python's `TypeError`, in its words.
pub(crate) fn verify_twilio_signature(
    payload: &[u8],
    signature: &str,
    auth_token: &str,
    url: Option<&str>,
) -> Result<bool, RoomKitError> {
    let Some(url) = url.filter(|url| !url.is_empty()) else {
        return Ok(false);
    };
    if signature.is_empty() {
        return Ok(false);
    }
    let Ok(body) = std::str::from_utf8(payload) else {
        return Ok(false);
    };
    if !body_hash_holds(url, payload) {
        return Ok(false);
    }
    let signed = signed_text(url, body);
    if !signature.is_ascii() {
        return Err(RoomKitError::Type(
            "comparing strings with non-ASCII characters is not supported".to_owned(),
        ));
    }
    let Ok(tag) = STANDARD.decode(signature) else {
        return Ok(false);
    };
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, auth_token.as_bytes());
    Ok(hmac::verify(&key, signed.as_bytes(), &tag).is_ok())
}

/// Whether `body` is the one the hash `url` may name for it holds, the
/// `bodySHA256` Twilio adds to the URL of a JSON body it signs: the
/// SHA-256 of the body, in hexadecimal, of either case. A URL that names no
/// such hash holds any body, a form's, whose parameters the signature
/// covers. Python's check reads no such hash, so any JSON body verifies
/// with the signature of its URL; this one checks it (HITL 8ab11c41,
/// RMK-2284).
fn body_hash_holds(url: &str, body: &[u8]) -> bool {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let query = query.split_once('#').map_or(query, |(query, _)| query);
    let named = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == "bodySHA256");
    let Some((_, expected)) = named else {
        return true;
    };
    let digest = ring::digest::digest(&ring::digest::SHA256, body);
    let written = digest
        .as_ref()
        .iter()
        .fold(String::new(), |mut written, byte| {
            let _ = write!(written, "{byte:02x}");
            written
        });
    written.eq_ignore_ascii_case(expected)
}

/// The text Twilio signs: `url`, then each parameter of `body`, sorted by
/// name, written as its name then its value.
fn signed_text(url: &str, body: &str) -> String {
    let mut signed = url.to_owned();
    for (name, value) in parameters_of(body) {
        signed.push_str(name);
        signed.push_str(&value);
    }
    signed
}

/// The parameters of `body` read as a form, by name, as Python's check
/// reads them: each piece between two `&` that holds a `=`, its name the
/// text before the first one as it is written, its value the text after it
/// decoded ([`unquote_plus`]); a name written twice keeps its last value.
/// A piece without `=` is left out.
fn parameters_of(body: &str) -> BTreeMap<&str, String> {
    let pairs = body.split('&').filter_map(|piece| piece.split_once('='));
    pairs
        .map(|(name, value)| (name, unquote_plus(value)))
        .collect()
}

/// `text` as Python's `urllib.parse.unquote_plus` reads it: a `+` as a
/// space, each `%` and two hexadecimal digits as the byte they write, any
/// other `%` as it is; the bytes of each run of ASCII characters read as
/// UTF-8, each that is none as U+FFFD, and the characters beyond ASCII as
/// they are.
fn unquote_plus(text: &str) -> String {
    let mut read = String::with_capacity(text.len());
    let mut bytes = Vec::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if !character.is_ascii() {
            read.push_str(&String::from_utf8_lossy(&bytes));
            bytes.clear();
            read.push(character);
            continue;
        }
        let byte = match character {
            '+' => b' ',
            '%' => {
                let mut ahead = characters.clone();
                let digits = (ahead.next().and_then(hex), ahead.next().and_then(hex));
                if let (Some(high), Some(low)) = digits {
                    characters = ahead;
                    high * 16 + low
                } else {
                    b'%'
                }
            }
            // An ASCII character is one byte.
            _ => u8::try_from(character).unwrap_or(b'?'),
        };
        bytes.push(byte);
    }
    read.push_str(&String::from_utf8_lossy(&bytes));
    read
}

/// The value of `character` as a hexadecimal digit, in either case.
fn hex(character: char) -> Option<u8> {
    let digit = character.to_digit(16)?;
    u8::try_from(digit).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Python's `unquote_plus` gives, a byte that is no UTF-8 and a
    /// `%` that writes none among them.
    #[test]
    fn a_value_is_decoded_as_python_s_unquote_plus_decodes_it() {
        assert_eq!(unquote_plus("H%C3%A9llo+w%C3%B6rld"), "Héllo wörld");
        assert_eq!(unquote_plus("100%25+%E2%9C%93"), "100% ✓");
        assert_eq!(unquote_plus("caf%E9"), "caf\u{fffd}");
        assert_eq!(unquote_plus("%zz%4"), "%zz%4");
        assert_eq!(unquote_plus("%C3é%A9"), "\u{fffd}é\u{fffd}");
        assert_eq!(unquote_plus("two%20%20spaces"), "two  spaces");
    }

    /// The parameters signed: a name as it is written, sorted, a name sent
    /// twice by its last value, a piece without `=` left out.
    #[test]
    fn the_signed_text_is_the_url_and_the_sorted_parameters() {
        let signed = signed_text(
            "https://h.example/in",
            "Tag=b&Media+Url=x&Flag&Tag=a&A=%2B1",
        );
        assert_eq!(signed, "https://h.example/inA+1Media+UrlxTaga");
    }
}
