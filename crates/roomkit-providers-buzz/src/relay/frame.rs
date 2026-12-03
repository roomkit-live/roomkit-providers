//! What buzzkit's reader makes of a frame of the relay, as Python reads it:
//! `json.loads`, then the frame's fields by their index.
//!
//! A frame that does not parse, is empty, or names nothing the reader reads
//! is skipped. A frame whose fields Python fails to read (an object or a
//! number in place of a list, a field missing, a subscription that is a
//! list) fails the reader with the words of Python's exception, as it ends
//! buzzkit's reader: the subscription ends with it, and the source
//! connects again.

use serde_json::Value;

use super::connection::SUBSCRIPTION;
use crate::json::truthy;

/// What `msg[i]` raises past the frame's end.
const OUT_OF_RANGE: &str = "list index out of range";

/// The white space Python's `json` reads around a value.
const JSON_SPACE: [char; 4] = [' ', '\t', '\n', '\r'];

/// What the reader knows as it reads a frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Known {
    /// Whether the subscription is asked: buzzkit's `_subs` holds it.
    pub(super) subscribed: bool,
    /// Whether a publication of the connection waits for its OK. buzzkit's
    /// `_pending_ok` also keeps those left unanswered on an earlier
    /// connection of its client; the crate counts its connection's only.
    pub(super) pending: bool,
}

/// What the reader does with a frame.
#[derive(Debug, PartialEq)]
pub(super) enum Read {
    /// Nothing.
    Skipped,
    /// An event of the subscription, handed on.
    Event(Value),
    /// An OK: the event it answers, whether it accepted it, its words.
    Answered {
        id: Value,
        accepted: bool,
        message: Value,
    },
    /// The relay's NIP-42 challenge.
    Challenged(String),
    /// The relay closed the subscription.
    Closed,
    /// A notice, logged.
    Notice(Value),
    /// The reader fails, with the words of what Python raises.
    Failed(String),
}

/// `text`, a frame of the relay, as buzzkit's `_read_loop` reads it,
/// knowing `known`.
pub(super) fn read(text: &str, known: Known) -> Read {
    let frame = match serde_json::from_str::<Value>(text) {
        Ok(frame) => frame,
        Err(_) if is_python_number(text) => return Read::Failed(number_words(text)),
        Err(_) => return Read::Skipped,
    };
    if !truthy(&frame) {
        return Read::Skipped;
    }
    let fields = match &frame {
        Value::Array(fields) => fields,
        // `msg[0]` of a dict is its key 0, which JSON never writes.
        Value::Object(_) => return Read::Failed("0".to_owned()),
        // `msg[0]` of a text is its first sign, which names no frame.
        Value::String(_) => return Read::Skipped,
        Value::Number(_) => return Read::Failed(number_words(text)),
        Value::Null | Value::Bool(_) => return Read::Failed(not_subscriptable(&frame)),
    };
    let read = match fields.first().and_then(Value::as_str) {
        Some("EVENT") => event(fields, known),
        Some("OK") => answered(fields, known),
        Some("AUTH") => field(fields, 1).and_then(challenge),
        Some("EOSE") => ours(fields, known).map(|_| Read::Skipped),
        Some("CLOSED") => {
            ours(fields, known).map(|ours| if ours { Read::Closed } else { Read::Skipped })
        }
        Some("NOTICE") => {
            let notice = fields.get(1).cloned().unwrap_or_else(|| Value::from(""));
            Ok(Read::Notice(notice))
        }
        _ => Ok(Read::Skipped),
    };
    read.unwrap_or_else(Read::Failed)
}

/// `msg[index]`.
fn field(fields: &[Value], index: usize) -> Result<&Value, String> {
    fields.get(index).ok_or_else(|| OUT_OF_RANGE.to_owned())
}

/// Whether the frame names the subscription: `_subs.get(msg[1])`, which
/// hashes the name first.
fn ours(fields: &[Value], known: Known) -> Result<bool, String> {
    let name = field(fields, 1)?;
    unhashable(name)?;
    Ok(known.subscribed && name == SUBSCRIPTION)
}

/// An EVENT: the event `msg[2]`, where the frame names the subscription.
fn event(fields: &[Value], known: Known) -> Result<Read, String> {
    if !ours(fields, known)? {
        return Ok(Read::Skipped);
    }
    Ok(Read::Event(field(fields, 2)?.clone()))
}

/// An OK: buzzkit's `_on_ok`. Its id is looked up among the publications
/// that wait, which hashes it, unless none waits.
fn answered(fields: &[Value], known: Known) -> Result<Read, String> {
    let id = field(fields, 1)?;
    if known.pending {
        unhashable(id)?;
    }
    Ok(Read::Answered {
        id: id.clone(),
        accepted: fields.get(2).is_some_and(truthy),
        message: fields.get(3).cloned().unwrap_or_else(|| Value::from("")),
    })
}

/// The challenge of an AUTH, which buzzkit's native code takes as a text
/// only.
fn challenge(challenge: &Value) -> Result<Read, String> {
    match challenge {
        Value::String(challenge) => Ok(Read::Challenged(challenge.clone())),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => Err(format!(
            "argument 'challenge': '{}' object cannot be converted to 'PyString'",
            python_type(other)
        )),
    }
}

/// Fails as Python fails to hash a list or a dict.
fn unhashable(value: &Value) -> Result<(), String> {
    match value {
        Value::Array(_) | Value::Object(_) => {
            Err(format!("unhashable type: '{}'", python_type(value)))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Ok(()),
    }
}

/// The name of the type Python's `json` reads `value` as.
fn python_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_i64() || number.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn not_subscriptable(value: &Value) -> String {
    format!("'{}' object is not subscriptable", python_type(value))
}

/// What `msg[0]` raises on a frame that is a number, its type read from
/// the text as Python's `json` reads it: an integer of any size, or a
/// float, `NaN` and the infinities among them.
fn number_words(text: &str) -> String {
    let number = text.trim_matches(JSON_SPACE);
    let float = number.contains(['.', 'e', 'E']) || !number.contains(|c: char| c.is_ascii_digit());
    let kind = if float { "float" } else { "int" };
    format!("'{kind}' object is not subscriptable")
}

/// Whether `text` is a number Python's `json` reads and `serde_json` does
/// not: `NaN`, an infinity, or one past `f64`'s range.
fn is_python_number(text: &str) -> bool {
    let number = text.trim_matches(JSON_SPACE);
    if matches!(number, "NaN" | "Infinity" | "-Infinity") {
        return true;
    }
    let unsigned = number.strip_prefix('-').unwrap_or(number);
    let (mantissa, exponent) = unsigned
        .split_once(['e', 'E'])
        .map_or((unsigned, None), |(m, e)| (m, Some(e)));
    let (whole, fraction) = mantissa
        .split_once('.')
        .map_or((mantissa, None), |(w, f)| (w, Some(f)));
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    let exponent_reads = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent_reads
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Known, Read, read};

    const SUBSCRIBED: Known = Known {
        subscribed: true,
        pending: false,
    };

    fn failed(words: &str) -> Read {
        Read::Failed(words.to_owned())
    }

    #[test]
    fn a_frame_python_reads_nothing_of_is_skipped() {
        let skipped = [
            "not json",
            "[]",
            "{}",
            "0",
            "-0.0",
            "null",
            "false",
            "\"\"",
            "\"EVENT\"",
            "[\"COUNT\", \"sub\", {}]",
            "[\"EVENT\", \"another\", {}]",
            "[\"EVENT\", \"another\"]",
            "[\"EOSE\", \"sub\"]",
            "[\"CLOSED\", \"another\"]",
            "[\"OK\", [\"x\"], true]",
        ];
        for text in skipped {
            let read = read(text, SUBSCRIBED);
            assert!(
                matches!(read, Read::Skipped | Read::Answered { .. }),
                "{text}: {read:?}"
            );
        }
        assert_eq!(
            read("[\"EVENT\", \"sub\", {}]", Known::default()),
            Read::Skipped
        );
    }

    #[test]
    fn a_frame_python_fails_on_fails_the_reader_in_its_words() {
        let pending = Known {
            subscribed: true,
            pending: true,
        };
        let cases = [
            ("{\"a\": 1}", SUBSCRIBED, "0"),
            ("5", SUBSCRIBED, "'int' object is not subscriptable"),
            (
                "123456789012345678901234567890",
                SUBSCRIBED,
                "'int' object is not subscriptable",
            ),
            ("1.5", SUBSCRIBED, "'float' object is not subscriptable"),
            (" NaN ", SUBSCRIBED, "'float' object is not subscriptable"),
            (
                "-Infinity",
                SUBSCRIBED,
                "'float' object is not subscriptable",
            ),
            ("1e400", SUBSCRIBED, "'float' object is not subscriptable"),
            ("true", SUBSCRIBED, "'bool' object is not subscriptable"),
            ("[\"EVENT\"]", SUBSCRIBED, "list index out of range"),
            (
                "[\"EVENT\", \"sub\"]",
                SUBSCRIBED,
                "list index out of range",
            ),
            (
                "[\"EVENT\", [\"sub\"]]",
                Known::default(),
                "unhashable type: 'list'",
            ),
            ("[\"OK\"]", SUBSCRIBED, "list index out of range"),
            ("[\"OK\", {\"id\": 1}]", pending, "unhashable type: 'dict'"),
            ("[\"EOSE\"]", SUBSCRIBED, "list index out of range"),
            ("[\"CLOSED\"]", SUBSCRIBED, "list index out of range"),
            ("[\"AUTH\"]", SUBSCRIBED, "list index out of range"),
            (
                "[\"AUTH\", 5]",
                SUBSCRIBED,
                "argument 'challenge': 'int' object cannot be converted to 'PyString'",
            ),
        ];
        for (text, known, words) in cases {
            assert_eq!(read(text, known), failed(words), "{text}");
        }
    }

    #[test]
    fn a_frame_of_the_subscription_is_read_as_buzzkit_reads_it() {
        let event = json!({"id": "e"});
        let frame = json!(["EVENT", "sub", event]).to_string();
        assert_eq!(read(&frame, SUBSCRIBED), Read::Event(event));
        assert_eq!(read("[\"CLOSED\", \"sub\"]", SUBSCRIBED), Read::Closed);
        assert_eq!(
            read("[\"OK\", \"e\", 1]", SUBSCRIBED),
            Read::Answered {
                id: Value::from("e"),
                accepted: true,
                message: Value::from(""),
            }
        );
        assert_eq!(
            read("[\"AUTH\", \"c\"]", SUBSCRIBED),
            Read::Challenged("c".to_owned())
        );
        assert_eq!(
            read("[\"NOTICE\"]", SUBSCRIBED),
            Read::Notice(Value::from(""))
        );
    }
}
