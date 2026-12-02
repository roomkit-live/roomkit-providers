//! A relay's event as Python's readers take it: a JSON object read member
//! by member, each as Python's `dict.get`, `str`, `int` and truth read it.

use roomkit_providers_client::delivery::python_str;
use serde_json::Value;

/// The member `name` of `event`, `None` where it has none or is no object.
pub(crate) fn member<'a>(event: &'a Value, name: &str) -> Option<&'a Value> {
    event.as_object()?.get(name)
}

/// The member `name` of `event` as Python's `str(event.get(name, ""))`
/// writes it.
pub(crate) fn text_of(event: &Value, name: &str) -> String {
    member(event, name).map(python_str).unwrap_or_default()
}

/// Whether `event`'s kind is `kind`, as Python's `event.get("kind") ==
/// kind` compares them: a number of that value, integer or float.
#[expect(
    clippy::float_cmp,
    reason = "Python's == between an int and a float is exact, and so is this"
)]
pub(crate) fn is_kind(event: &Value, kind: u16) -> bool {
    let read = member(event, "kind").and_then(Value::as_f64);
    read.is_some_and(|read| read == f64::from(kind))
}

/// Whether Python reads `value` as true: anything but `None`, `False`, a
/// zero, an empty text, list or object.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

/// `text` as Python's `str.strip()` takes it: without the white space at its
/// ends, the four separators of the C0 controls among it.
pub(crate) fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// Python's `int(event.get(name) or 0)`: the integer a member stands for, `0`
/// where it is missing or false.
///
/// # Errors
///
/// Python's words of a member `int` refuses: a text that writes no integer
/// (`ValueError`), anything else that is no number (`TypeError`).
pub(crate) fn int_of(event: &Value, name: &str) -> Result<i64, String> {
    let Some(value) = member(event, name).filter(|value| truthy(value)) else {
        return Ok(0);
    };
    match value {
        Value::Bool(flag) => Ok(i64::from(*flag)),
        Value::Number(number) => Ok(number_as_int(number)),
        Value::String(text) => parsed_int(text).ok_or_else(|| {
            let written = roomkit_core::rules::python_repr(text);
            format!("invalid literal for int() with base 10: {written}")
        }),
        Value::Null | Value::Array(_) | Value::Object(_) => Err(format!(
            "int() argument must be a string, a bytes-like object or a real number, not '{}'",
            python_type(value)
        )),
    }
}

/// A JSON number as Python's `int` takes it: an integer as it is, a float
/// toward zero, saturated where it is past 64 bits.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Python's int() takes a float toward zero; a float past 64 bits is saturated, a \
              timestamp is far within"
)]
fn number_as_int(number: &serde_json::Number) -> i64 {
    if let Some(integer) = number.as_i64() {
        return integer;
    }
    if number.as_u64().is_some() {
        return i64::MAX;
    }
    number.as_f64().map_or(0, |float| float.trunc() as i64)
}

/// The integer `text` writes as Python's `int(text)` reads it: blanks at its
/// ends, a sign, decimal digits with single underscores between them.
pub(crate) fn parsed_int(text: &str) -> Option<i64> {
    let text = python_strip(text);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let well_formed = !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits.chars().all(|c| c.is_ascii_digit() || c == '_');
    if !well_formed {
        return None;
    }
    let value: i64 = digits.replace('_', "").parse().ok()?;
    Some(if negative { -value } else { value })
}

/// The name of the Python type JSON reads `value` as.
const fn python_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// An item of an event's `tags`, as Python indexes it: a list by its items,
/// a text by its characters. Any other item is no tag here, where Python's
/// `len()` would raise.
#[derive(Debug)]
pub(crate) enum Tag<'a> {
    /// A list, the form NIP-01 writes.
    List(&'a [Value]),
    /// A text, which Python indexes by character.
    Text(Vec<char>),
}

impl Tag<'_> {
    /// How many items Python's `len()` counts.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::List(items) => items.len(),
            Self::Text(chars) => chars.len(),
        }
    }

    /// The item at `index`, as Python's `t[index]` reads it.
    pub(crate) fn at(&self, index: usize) -> Option<Value> {
        match self {
            Self::List(items) => items.get(index).cloned(),
            Self::Text(chars) => chars.get(index).map(|c| Value::from(c.to_string())),
        }
    }

    /// Whether its first item is the text `name`.
    pub(crate) fn named(&self, name: &str) -> bool {
        self.at(0).as_ref().and_then(Value::as_str) == Some(name)
    }
}

/// The tags of `event`, as Python's `event.get("tags") or []` iterates
/// them: none where it has no list of them.
pub(crate) fn tags_of(event: &Value) -> Vec<Tag<'_>> {
    let Some(Value::Array(items)) = member(event, "tags") else {
        return Vec::new();
    };
    let read = items.iter().filter_map(|item| match item {
        Value::Array(list) => Some(Tag::List(list)),
        Value::String(text) => Some(Tag::Text(text.chars().collect())),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
    });
    read.collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{int_of, tags_of, truthy};

    #[test]
    fn int_reads_as_python_s() {
        let read = |created_at| int_of(&json!({ "created_at": created_at }), "created_at");
        assert_eq!(read(json!(" 1_767 ")), Ok(1767));
        assert_eq!(read(json!(17.9)), Ok(17));
        assert_eq!(read(json!(null)), Ok(0));
        assert_eq!(read(json!("")), Ok(0));
        assert_eq!(
            read(json!("soon")),
            Err("invalid literal for int() with base 10: 'soon'".to_owned())
        );
        assert!(read(json!([1])).unwrap_err().contains("not 'list'"));
    }

    #[test]
    fn a_text_among_the_tags_is_indexed_by_character() {
        let event = json!({"tags": ["hx", ["e", "id"], 5]});
        let tags = tags_of(&event);
        assert_eq!(tags.len(), 2);
        assert!(tags[0].named("h"));
        assert_eq!(tags[0].at(1), Some(json!("x")));
        assert_eq!(tags[1].len(), 2);
        assert!(!truthy(&json!({})) && truthy(&json!(" ")));
    }
}
