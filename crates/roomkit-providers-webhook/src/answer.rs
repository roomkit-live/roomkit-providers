//! What the provider reads of an answer of success: the message's id, as
//! Python's provider reads it (RMK-2326).
//!
//! The webhook took the message whatever its answer's body says. Python's
//! reader keeps an answer's `message_id` as text: a string as it is, a
//! number as Python's `str` writes it (an integer in its digits, however
//! long; a float in Python's form); any other value, an answer that is no
//! JSON object or no JSON at all, names no id.

use std::collections::HashMap;

use roomkit_core::model::python_float;
use roomkit_providers_client::failure::past_mark;
use serde_json::value::RawValue;

/// The id an answer of success names, as Python's provider reads it.
pub(crate) fn message_id_of(body: &[u8]) -> Option<String> {
    let answer: HashMap<String, &RawValue> = serde_json::from_slice(past_mark(body)).ok()?;
    id_text(answer.get("message_id")?.get())
}

/// The id a `message_id` written as `raw` names: Python's `_id_text` of
/// what its reader makes of it.
fn id_text(raw: &str) -> Option<String> {
    match raw.as_bytes().first()? {
        b'"' => serde_json::from_str(raw).ok(),
        b'-' | b'0'..=b'9' => Some(number_text(raw)),
        _ => None,
    }
}

/// A JSON number as Python's `str` writes what its reader makes of it: an
/// integer as its digits, however long (`-0` is `0`); any other as the
/// float it reads.
fn number_text(raw: &str) -> String {
    let integer = !raw.contains(['.', 'e', 'E']);
    if !integer {
        return raw
            .parse::<f64>()
            .map_or_else(|_| raw.to_owned(), python_float);
    }
    if raw
        .trim_start_matches('-')
        .bytes()
        .all(|digit| digit == b'0')
    {
        return "0".to_owned();
    }
    raw.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Python (roomkit 973e1de46): WebhookHTTPProvider's id of each answer.
    #[test]
    fn an_answer_names_its_id_as_python_reads_it() {
        let read = |body: &str| message_id_of(body.as_bytes());
        assert_eq!(read(r#"{"message_id": "m-1"}"#).as_deref(), Some("m-1"));
        assert_eq!(read(r#"{"message_id": 42}"#).as_deref(), Some("42"));
        assert_eq!(read(r#"{"message_id": -0}"#).as_deref(), Some("0"));
        assert_eq!(read(r#"{"message_id": 4.5}"#).as_deref(), Some("4.5"));
        assert_eq!(read(r#"{"message_id": 1e16}"#).as_deref(), Some("1e+16"));
        let long = r#"{"message_id": 123456789012345678901234567890}"#;
        assert_eq!(
            read(long).as_deref(),
            Some("123456789012345678901234567890")
        );
        let none = [
            r#"{"message_id": true}"#,
            r#"{"message_id": null}"#,
            r#"{"message_id": ["m"]}"#,
            r#"{"message_id": {"id": "m"}}"#,
            "[1, 2]",
            r#""ok""#,
            "done",
            "",
        ];
        assert!(none.iter().all(|body| read(body).is_none()));
        assert_eq!(
            read(r#"{"message_id": "a", "message_id": "b"}"#).as_deref(),
            Some("b")
        );
    }
}
