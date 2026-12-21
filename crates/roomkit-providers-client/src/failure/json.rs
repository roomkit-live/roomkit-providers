//! A secret inside JSON: as a JSON text may write it, and in the values a
//! document decodes to.

use roomkit_core::model::Metadata;
use serde_json::Value;

use super::exit::{MARK, Secrets};

/// The UTF-16 unit the start of `text` writes as a JSON escape does, `\u`
/// and four hexadecimal digits in either case, and what follows it.
fn unit_of_an_escape(text: &str) -> Option<(u16, &str)> {
    let (digits, rest) = text.strip_prefix("\\u")?.split_at_checked(4)?;
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    Some((u16::from_str_radix(digits, 16).ok()?, rest))
}

/// The letter of the short escape JSON has for `c`.
const fn short_escape(c: char) -> Option<char> {
    match c {
        '"' | '\\' | '/' => Some(c),
        '\u{8}' => Some('b'),
        '\u{c}' => Some('f'),
        '\n' => Some('n'),
        '\r' => Some('r'),
        '\t' => Some('t'),
        _ => None,
    }
}

/// What follows `c` at the start of `text`, written as a JSON string may
/// escape it: by its UTF-16 units, or by the short escape it has.
pub(super) fn after_an_escape(text: &str, c: char) -> Option<&str> {
    let mut units = [0; 2];
    let mut units = c.encode_utf16(&mut units).iter();
    let by_units = units.try_fold(text, |rest, unit| {
        let (written, rest) = unit_of_an_escape(rest)?;
        (written == *unit).then_some(rest)
    });
    by_units.or_else(|| text.strip_prefix('\\')?.strip_prefix(short_escape(c)?))
}

impl Secrets {
    /// `text`, what a server answered, with none of the secrets in it: as
    /// it came when it holds none.
    ///
    /// A JSON document is searched in what it decodes to, its members'
    /// names included, for its writer chose which characters to escape and
    /// its reader undoes them; one that holds a secret is written anew. Any
    /// other text is searched as it is.
    pub(crate) fn out_of_answer(&self, text: &str) -> String {
        let document = text.strip_prefix('\u{feff}').unwrap_or(text);
        let Ok(document) = serde_json::from_str::<Value>(document) else {
            return self.out_of_said(text);
        };
        let cleaned = self.out_of_value(&document);
        // The text is searched too: a member written twice is read once.
        if cleaned == document && self.out_of(text) == text {
            text.to_owned()
        } else {
            cleaned.to_string()
        }
    }

    /// `members` with none of the secrets in their names and values.
    pub(super) fn out_of_members(&self, members: &Metadata) -> Metadata {
        let cleaned = members.iter();
        cleaned
            .map(|(name, value)| (self.out_of_said(name), self.out_of_value(value)))
            .collect()
    }

    fn out_of_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.out_of_said(text)),
            Value::Array(items) => items.iter().map(|item| self.out_of_value(item)).collect(),
            Value::Object(members) => Value::Object(self.out_of_members(members)),
            // A key may be digits alone, which a server may write unquoted.
            Value::Number(number)
                if self.out_of_said(&number.to_string()) != number.to_string() =>
            {
                Value::String(MARK.to_owned())
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        }
    }
}
