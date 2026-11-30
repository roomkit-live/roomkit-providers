//! Message entities, and whether a message addresses the bot: Python's
//! `entity_text` and `mentions_bot` (`entities.py`).
//!
//! Python finds a bot's `@handle` written as plain text with a
//! case-insensitive regular expression. This port compares each character
//! of the handle by its case folding, the dotted and dotless i read as `i`,
//! and reads the long s, the Kelvin sign and the two i as letters of the
//! ASCII class around it, as that expression does. One difference is
//! named: a character Python's expression equates with another by a
//! simple case mapping that the folding does not share is compared by the
//! folding.

use serde_json::{Map, Value};

use super::casefold::FOLDED;
use super::entities_of;

/// Python's `str.casefold` of `text`: each character's full case folding.
fn casefold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        match FOLDED.binary_search_by(|(k, _)| k.cmp(&c)) {
            Ok(at) => folded.push_str(FOLDED.get(at).map_or("", |entry| entry.1)),
            Err(_) => folded.extend(c.to_lowercase()),
        }
    }
    folded
}

/// A member that is an integer, not a boolean.
fn int_member(entity: &Map<String, Value>, key: &str) -> Option<i64> {
    entity.get(key)?.as_i64()
}

/// The stretch of `text` an entity covers: Python's `entity_text(text,
/// entity)`. The entity's `offset` and `length` count UTF-16 code units,
/// as Telegram counts them; a stretch that cuts a pair of surrogates reads
/// its half as U+FFFD. Empty where either is no integer or is negative.
#[must_use]
pub fn entity_text(text: &str, entity: &Map<String, Value>) -> String {
    let (Some(offset), Some(length)) = (int_member(entity, "offset"), int_member(entity, "length"))
    else {
        return String::new();
    };
    let (Ok(offset), Ok(length)) = (usize::try_from(offset), usize::try_from(length)) else {
        return String::new();
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = offset.min(units.len());
    let end = offset.saturating_add(length).min(units.len());
    String::from_utf16_lossy(units.get(start..end).unwrap_or_default())
}

/// Python's `==` of a JSON value and an integer: a number of that value,
/// or a boolean of it (`True == 1`).
fn equals(value: Option<&Value>, number: i64) -> bool {
    match value {
        Some(Value::Number(n)) => {
            n.as_i64() == Some(number) || (n.is_f64() && n.as_f64() == Some(python_float(number)))
        }
        Some(Value::Bool(b)) => i64::from(*b) == number,
        _ => false,
    }
}

/// `number` as Python's `==` reads an integer against a float: its value
/// as a float.
#[expect(
    clippy::cast_precision_loss,
    reason = "Python compares an int to a float by the int's value as a float"
)]
fn python_float(number: i64) -> f64 {
    number as f64
}

/// Whether `c` is in `[A-Za-z0-9_]` as a case-insensitive expression of
/// Python's reads it: the letters whose case maps to an ASCII one (the long
/// s, the Kelvin sign, the dotless and the dotted i) among them.
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '\u{17f}' | '\u{212a}' | '\u{131}' | '\u{130}')
}

/// A character as Python's case-insensitive expression compares it: its
/// case folding, the dotless and the dotted i as `i`.
fn compared(c: char) -> String {
    match c {
        '\u{131}' | '\u{130}' => "i".to_owned(),
        _ => casefold(&c.to_string()),
    }
}

/// Whether `handle` stands in `text` as a word of its own, case aside:
/// Python's `(?<![A-Za-z0-9_])@handle(?![A-Za-z0-9_])` with `IGNORECASE`.
fn written_alone(text: &str, handle: &str) -> bool {
    let wanted: Vec<String> = handle.chars().map(compared).collect();
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len()).any(|at| {
        let before = at.checked_sub(1).and_then(|b| chars.get(b)).copied();
        if before.is_some_and(word) || chars.len() - at < wanted.len() {
            return false;
        }
        let matched = wanted
            .iter()
            .zip(chars.get(at..).unwrap_or_default())
            .all(|(w, &c)| *w == compared(c));
        matched && !chars.get(at + wanted.len()).copied().is_some_and(word)
    })
}

/// Whether a message addresses the bot, the fact and not the policy:
/// Python's `mentions_bot(msg, bot_username=None, bot_id=None)`. True on a
/// reply to the bot's message, an unqualified command or one naming the
/// bot, a `mention` of `@bot_username`, a `text_mention` of the bot's id,
/// or `@bot_username` written as plain text; false when neither identifier
/// is given.
#[must_use]
pub fn mentions_bot(
    message: &Map<String, Value>,
    bot_username: Option<&str>,
    bot_id: Option<i64>,
) -> bool {
    let bot_username = bot_username.filter(|name| !name.is_empty());
    if bot_username.is_none() && bot_id.is_none() {
        return false;
    }
    if let Some(id) = bot_id
        && replies_to(message, id)
    {
        return true;
    }
    let text = text_of(message);
    let username = bot_username
        .map(|name| name.strip_prefix('@').unwrap_or(name))
        .filter(|name| !name.is_empty());
    let handle = username.map(|name| format!("@{name}"));
    for entity in entities_of(message) {
        if addressed_by(&entity, text, username, handle.as_deref(), bot_id) {
            return true;
        }
    }
    handle.is_some_and(|handle| written_alone(text, &handle))
}

/// Python's `text = msg.get("text")`, else its `caption`, else empty.
fn text_of(message: &Map<String, Value>) -> &str {
    if let Some(Value::String(text)) = message.get("text") {
        return text;
    }
    match message.get("caption") {
        Some(Value::String(caption)) => caption,
        _ => "",
    }
}

/// Whether the message replies to one the bot `id` sent.
fn replies_to(message: &Map<String, Value>, id: i64) -> bool {
    let reply = message.get("reply_to_message").and_then(Value::as_object);
    let from = reply
        .and_then(|reply| reply.get("from"))
        .and_then(Value::as_object);
    equals(from.and_then(|from| from.get("id")), id)
}

/// Whether one entity addresses the bot: a command, a mention, a text
/// mention.
fn addressed_by(
    entity: &Map<String, Value>,
    text: &str,
    username: Option<&str>,
    handle: Option<&str>,
    bot_id: Option<i64>,
) -> bool {
    match entity.get("type").and_then(Value::as_str) {
        Some("bot_command") => {
            let command = entity_text(text, entity);
            match command.split_once('@') {
                None => !command.is_empty(),
                Some((_, target)) => {
                    username.is_some_and(|name| casefold(target) == casefold(name))
                }
            }
        }
        Some("mention") => {
            handle.is_some_and(|handle| casefold(&entity_text(text, entity)) == casefold(handle))
        }
        Some("text_mention") => bot_id.is_some_and(|id| {
            let user = entity.get("user").and_then(Value::as_object);
            user.is_some_and(|user| equals(user.get("id"), id))
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn object(value: &Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    // Python: an emoji before the mention moves its offset by two UTF-16
    // units, which entity_text counts.
    #[test]
    fn an_entity_is_sliced_in_utf_16_units() {
        let text = "\u{1f600} @bot hi";
        let entity = object(&json!({"type": "mention", "offset": 3, "length": 4}));
        assert_eq!(entity_text(text, &entity), "@bot");
        let negative = object(&json!({"offset": -1, "length": 2}));
        assert_eq!(entity_text(text, &negative), "");
    }

    // Python: casefold("STRASSE") == casefold("straße").
    #[test]
    fn case_is_folded_as_python_folds_it() {
        assert_eq!(casefold("STRASSE"), casefold("stra\u{df}e"));
    }
}
