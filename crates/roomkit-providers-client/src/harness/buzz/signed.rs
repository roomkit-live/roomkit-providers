//! A request and a frame the client signed, written as the fixture writes
//! Python's once checked: each event's id, signature and time, and
//! NIP-98's nonce, payload and URL.

use std::ops::RangeInclusive;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value};

use super::{BODY_SHA256, ID, KIND_HTTP_AUTH, NONCE, NOW, PORT, SIG, Verifies};
use crate::harness::fake::Seen;

/// `seen` written as the fixture writes Python's request, where its signed
/// events check: its body's id, signature and time, and its authorization
/// decoded, each of them in its turn. Anything that does not check is
/// left as it was sent, which then differs.
pub(super) fn written_as_python<V: Verifies>(seen: &mut Seen, within: &RangeInclusive<i64>) {
    let body: Option<Value> = serde_json::from_slice(&seen.body).ok();
    let port = seen
        .headers
        .get("host")
        .and_then(|host| host.rsplit_once(':'));
    let port = port.map(|(_, port)| port.to_owned());
    if let Some(authorization) = seen.headers.get("authorization") {
        let decoded =
            authorization_written::<V>(authorization, &seen.body, port.as_deref(), within);
        if let Some(decoded) = decoded {
            seen.headers
                .insert("authorization".to_owned(), decoded.clone());
            for (name, value) in &mut seen.lines {
                if name == "authorization" {
                    value.clone_from(&decoded);
                }
            }
        }
    }
    if let Some(mut body) = body
        && signed_written::<V>(&mut body, within)
    {
        seen.body = body.to_string().into_bytes();
    }
}

/// NIP-98's `Nostr <base64 event>`, as the fixture writes it, where its
/// event checks: signed, of NIP-98's kind, its nonce a UUID, its payload
/// the hash of `body`; the fake's `port` written `<port>` in its URL.
fn authorization_written<V: Verifies>(
    authorization: &str,
    body: &[u8],
    port: Option<&str>,
    within: &RangeInclusive<i64>,
) -> Option<String> {
    let encoded = authorization.strip_prefix("Nostr ")?;
    let mut event: Value = serde_json::from_slice(&STANDARD.decode(encoded).ok()?).ok()?;
    if event["kind"].as_u64() != Some(KIND_HTTP_AUTH) || !signed_written::<V>(&mut event, within) {
        return None;
    }
    for tag in event["tags"].as_array_mut()? {
        let tag = tag.as_array_mut()?;
        let (Some(name), Some(value)) = (tag.first().cloned(), tag.get_mut(1)) else {
            continue;
        };
        let text = value.as_str()?.to_owned();
        match name.as_str()? {
            "nonce" if is_uuid(&text) => *value = Value::from(NONCE),
            "payload" if text == V::sha256(body) => *value = Value::from(BODY_SHA256),
            "u" => {
                let at = port.map(|port| format!(":{port}/"));
                let written = at.map(|at| text.replacen(&at, &format!(":{PORT}/"), 1));
                *value = Value::from(written.unwrap_or(text));
            }
            _ => {}
        }
    }
    Some(format!("Nostr {event}"))
}

/// Writes `<id>`, `<sig>` and `<now>` into `event` in place of its id,
/// signature and time, where it verifies and its time lies `within` the
/// replay: whether it did.
pub(in crate::harness::buzz) fn signed_written<V: Verifies>(
    event: &mut Value,
    within: &RangeInclusive<i64>,
) -> bool {
    let timely = event["created_at"]
        .as_i64()
        .is_some_and(|at| within.contains(&at));
    if !timely || !V::verifies(event) {
        return false;
    }
    let members: &mut Map<String, Value> = event.as_object_mut().unwrap();
    members.insert("id".to_owned(), Value::from(ID));
    members.insert("sig".to_owned(), Value::from(SIG));
    members.insert("created_at".to_owned(), Value::from(NOW));
    true
}

/// Whether `text` is a UUID as Python's `str(uuid4())` writes it: 8, 4, 4,
/// 4 and 12 lowercase hex digits, its version 4.
fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    let lengths = groups.iter().map(|group| group.len()).collect::<Vec<_>>();
    let hex = text
        .bytes()
        .all(|byte| byte == b'-' || matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    lengths == [8, 4, 4, 4, 12] && hex && groups[2].starts_with('4')
}

#[cfg(test)]
mod tests {
    use super::is_uuid;

    #[test]
    fn a_nonce_is_a_version_4_uuid() {
        assert!(is_uuid("3f2b8c1e-9d4a-4b6f-8e2d-1a2b3c4d5e6f"));
        assert!(!is_uuid("3f2b8c1e-9d4a-1b6f-8e2d-1a2b3c4d5e6f"));
        assert!(!is_uuid("3F2B8C1E-9D4A-4B6F-8E2D-1A2B3C4D5E6F"));
    }
}
