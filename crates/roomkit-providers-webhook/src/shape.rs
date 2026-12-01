//! What the provider sends of an event: the body and the headers, Python's
//! `build_payload` and `build_headers`, which a subclass overrides there
//! and a [`WebhookShape`] overrides here.

use std::fmt::Write as _;

use ring::hmac;
use roomkit_core::model::{RoomEvent, python_float};
use serde_json::{Value, json};

use crate::HttpProviderConfig;

/// The header a signed body's HMAC-SHA256 is sent in.
pub const SIGNATURE_HEADER: &str = "X-RoomKit-Signature";

/// How a webhook provider shapes what it sends: Python's `build_payload`
/// and `build_headers`, the extension points of `WebhookHTTPProvider`,
/// which a subclass overrides to send another body (a Slack or Teams
/// rendering) or to sign another way. Each method has RoomKit's form by
/// default, [`envelope`] and [`signed_headers`]; [`RoomKitEnvelope`] keeps
/// both. A shape whose headers name no `Content-Type` is sent with
/// `application/json` all the same, where httpx would send none.
///
/// ```
/// use roomkit_core::model::RoomEvent;
/// use roomkit_providers_webhook::{HttpProviderConfig, WebhookShape};
/// use serde_json::{Value, json};
///
/// /// A Slack incoming webhook's body: the text alone.
/// struct Slack;
///
/// impl WebhookShape for Slack {
///     fn build_payload(
///         &self,
///         _config: &HttpProviderConfig,
///         _event: &RoomEvent,
///         _to: &str,
///         text: &str,
///     ) -> Value {
///         json!({"text": text})
///     }
/// }
/// ```
pub trait WebhookShape: Send + Sync + 'static {
    /// The JSON body sent for `event` to `to`, `text` its extracted text:
    /// Python's `build_payload(event, to, text)`. RoomKit's envelope by
    /// default ([`envelope`]).
    fn build_payload(
        &self,
        config: &HttpProviderConfig,
        event: &RoomEvent,
        to: &str,
        text: &str,
    ) -> Value {
        let _ = config;
        envelope(event, to, text)
    }

    /// The headers of a request whose body is `body`, the serialized
    /// payload, in order: Python's `build_headers(body)`. RoomKit's by
    /// default ([`signed_headers`]).
    fn build_headers(&self, config: &HttpProviderConfig, body: &str) -> Vec<(String, String)> {
        signed_headers(config, body)
    }
}

/// RoomKit's own shape: its envelope, its headers and its signature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomKitEnvelope;

impl WebhookShape for RoomKitEnvelope {}

/// RoomKit's envelope of `event` for `to`, `text` its extracted text:
/// Python's `build_payload`, `{recipient_id, channel_id, room_id, content:
/// {type: "text", body}, metadata}`, the event's metadata as it is.
#[must_use]
pub fn envelope(event: &RoomEvent, to: &str, text: &str) -> Value {
    json!({
        "recipient_id": to,
        "channel_id": event.source.channel_id.as_str(),
        "room_id": event.room_id.as_str(),
        "content": {"type": "text", "body": text},
        "metadata": event.metadata,
    })
}

/// RoomKit's headers for `body`: Python's `build_headers`, a dict built
/// in order: `Content-Type: application/json`, then the configured headers,
/// one of the very same name replacing it in place, then the
/// HMAC-SHA256 of `body`, keyed by the secret, in lower-case hexadecimal,
/// as `X-RoomKit-Signature` when a secret is set, an empty one included.
/// Names differing by their case alone are distinct keys, as in Python's
/// dict.
#[must_use]
pub fn signed_headers(config: &HttpProviderConfig, body: &str) -> Vec<(String, String)> {
    let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
    for (name, value) in &config.headers {
        set(&mut headers, name, value.clone());
    }
    if let Some(secret) = &config.secret {
        set(&mut headers, SIGNATURE_HEADER, signature(secret, body));
    }
    headers
}

/// Python's `headers[name] = value`: the value of the key `name`, in its
/// place, or a new key last.
fn set(headers: &mut Vec<(String, String)>, name: &str, value: String) {
    match headers.iter_mut().find(|(held, _)| held == name) {
        Some((_, held)) => *held = value,
        None => headers.push((name.to_owned(), value)),
    }
}

/// The HMAC-SHA256 of `body` keyed by `secret`, in lower-case hexadecimal:
/// Python's `hmac.new(secret.encode(), body.encode(), sha256).hexdigest()`.
#[must_use]
pub fn signature(secret: &str, body: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, body.as_bytes());
    let mut written = String::with_capacity(64);
    for byte in tag.as_ref() {
        // Writing to a String cannot fail.
        let _written = write!(written, "{byte:02x}");
    }
    written
}

/// `value` as Python's `json.dumps(value)` writes it, with its defaults:
/// `", "` and `": "` between members, every character past ASCII and every
/// control character escaped (`\uXXXX`, in lower case, a pair of
/// surrogates past the first plane), a float as Python's `repr`. The
/// signature is the HMAC of these very bytes.
#[must_use]
pub fn python_json(value: &Value) -> String {
    let mut written = String::new();
    write_value(value, &mut written);
    written
}

fn write_value(value: &Value, written: &mut String) {
    match value {
        Value::Null => written.push_str("null"),
        Value::Bool(true) => written.push_str("true"),
        Value::Bool(false) => written.push_str("false"),
        Value::Number(number) => {
            let text = match (number.as_i64(), number.as_u64(), number.as_f64()) {
                (Some(integer), ..) => integer.to_string(),
                (None, Some(integer), _) => integer.to_string(),
                (None, None, Some(float)) => python_float(float),
                (None, None, None) => number.to_string(),
            };
            written.push_str(&text);
        }
        Value::String(text) => write_text(text, written),
        Value::Array(items) => {
            written.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    written.push_str(", ");
                }
                write_value(item, written);
            }
            written.push(']');
        }
        Value::Object(members) => {
            written.push('{');
            for (at, (name, member)) in members.iter().enumerate() {
                if at > 0 {
                    written.push_str(", ");
                }
                write_text(name, written);
                written.push_str(": ");
                write_value(member, written);
            }
            written.push('}');
        }
    }
}

/// A JSON string as Python's `ensure_ascii` writes it: what is not a
/// printable ASCII character (` ` to `~`) escaped.
fn write_text(text: &str, written: &mut String) {
    written.push('"');
    for character in text.chars() {
        match character {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            '\u{8}' => written.push_str("\\b"),
            '\u{c}' => written.push_str("\\f"),
            ' '..='~' => written.push(character),
            _ => {
                let mut units = [0_u16; 2];
                for unit in character.encode_utf16(&mut units) {
                    let _written = write!(written, "\\u{unit:04x}");
                }
            }
        }
    }
    written.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python: json.dumps({"a": "é📦\x7f\x07\"\\", "b": [1, 0.1, 1e16, -0.0,
    // True, None]})
    #[test]
    fn the_json_is_written_as_python_writes_it() {
        let value = json!({"a": "é📦\u{7f}\u{7}\"\\", "b": [1, 0.1, 1e16, -0.0, true, null]});
        assert_eq!(
            python_json(&value),
            r#"{"a": "\u00e9\ud83d\udce6\u007f\u0007\"\\", "b": [1, 0.1, 1e+16, -0.0, true, null]}"#
        );
    }

    // Python: hmac.new(b"key", b"body", sha256).hexdigest()
    #[test]
    fn the_signature_is_python_s_hexdigest() {
        assert_eq!(
            signature("key", "body"),
            "515aae133b435d4000956731f68ae5cf5eb85d4f0dc6a546d2bfcd3595ec1ae1"
        );
    }
}
