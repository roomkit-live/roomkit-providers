//! JSON as discord.py writes and reads it.

use std::fmt::Write as _;

use serde_json::Value;

/// `value` as discord.py writes a request's body: `json.dumps(obj,
/// separators=(',', ':'), ensure_ascii=True)`, each character past ASCII
/// written as its `\uXXXX` escape, one of a pair past the basic plane.
pub(crate) fn python_compact(value: &Value) -> String {
    let written = value.to_string();
    let mut ascii = String::with_capacity(written.len());
    for c in written.chars() {
        if c.is_ascii() && c != '\u{7f}' {
            ascii.push(c);
            continue;
        }
        let mut units = [0_u16; 2];
        for unit in c.encode_utf16(&mut units) {
            let _ = write!(ascii, "\\u{unit:04x}");
        }
    }
    ascii
}

/// What a member a JSON value lacks reads as.
static NULL: Value = Value::Null;

/// The member `name` of `value`: null where it has none, or where `value`
/// is no object, as Python's `dict.get` gives `None`.
pub(crate) fn member<'a>(value: &'a Value, name: &str) -> &'a Value {
    value.get(name).unwrap_or(&NULL)
}

/// An id as Discord writes one, a string of digits, in its text; a number
/// in its digits.
pub(crate) fn id_of(value: &Value) -> Option<String> {
    match value {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::python_compact;

    #[test]
    fn a_body_is_written_as_discord_py_writes_it() {
        let body = json!({"content": "\u{e0} \u{2713} \u{1f4e6}\u{7f}\n", "tts": false});
        assert_eq!(
            python_compact(&body),
            r#"{"content":"\u00e0 \u2713 \ud83d\udce6\u007f\n","tts":false}"#
        );
    }
}
