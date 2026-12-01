//! What Python decides of the JSON values a reader handles: the
//! whitespace its `str.strip` removes, a value's truth, its `==`, and the
//! name of a value's type in the words of the error a call on it raises.

use serde_json::Value;

/// The characters Python's `str.isspace` holds: those of the
/// bidirectional classes WS, B and S, and the space separators.
const SPACES: &[(char, char)] = &[
    ('\u{9}', '\u{d}'),
    ('\u{1c}', '\u{20}'),
    ('\u{85}', '\u{85}'),
    ('\u{a0}', '\u{a0}'),
    ('\u{1680}', '\u{1680}'),
    ('\u{2000}', '\u{200a}'),
    ('\u{2028}', '\u{2029}'),
    ('\u{202f}', '\u{202f}'),
    ('\u{205f}', '\u{205f}'),
    ('\u{3000}', '\u{3000}'),
];

/// Python's `str.isspace` of one character.
pub(crate) fn is_space(c: char) -> bool {
    SPACES.iter().any(|&(low, high)| (low..=high).contains(&c))
}

/// Python's `str.strip()`.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Python's `bool(value)` of a JSON value: false for `null`, `false`, a
/// zero, an empty text, list or object.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

/// Python's `left == right` of two JSON values: a boolean is the integer
/// it stands for, numbers compare by value, containers member by member.
pub(crate) fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(l, r)| equal(l, r))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(name, l)| right.get(name).is_some_and(|r| equal(l, r)))
        }
        (Value::Number(_) | Value::Bool(_), Value::Number(_) | Value::Bool(_)) => {
            number_of(left) == number_of(right)
        }
        _ => left == right,
    }
}

/// The number a boolean or a number stands for in Python's arithmetic.
fn number_of(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::Number(number) => number.as_f64(),
        Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// The name Python gives the type of the value JSON decodes to.
pub(crate) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn strip_removes_what_python_takes_for_space() {
        assert_eq!(strip("\u{1c} hi\u{3000}\n"), "hi");
        assert_eq!(strip("\u{200b}hi"), "\u{200b}hi");
    }

    #[test]
    fn truth_and_equality_are_python_s() {
        assert!(!truthy(&json!(0.0)) && !truthy(&json!("")) && !truthy(&json!({})));
        assert!(truthy(&json!("no")) && truthy(&json!([0])));
        assert!(equal(&json!(1), &json!(1.0)) && equal(&json!(true), &json!(1)));
        assert!(!equal(&json!("1"), &json!(1)));
        assert!(equal(&json!({"a": [1, false]}), &json!({"a": [1.0, 0]})));
    }

    #[test]
    fn types_are_named_as_python_names_them() {
        let named: Vec<_> = [
            json!(null),
            json!(1),
            json!(1.5),
            json!("x"),
            json!([]),
            json!({}),
        ]
        .iter()
        .map(type_name)
        .collect();
        assert_eq!(named, ["NoneType", "int", "float", "str", "list", "dict"]);
    }
}
