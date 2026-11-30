//! Twilio's webhook of a message received, read as Python reads it: the
//! message it brings (`parse_twilio_webhook`) and what it says, normalized
//! (`extract_twilio_meta`).
//!
//! Twilio posts a form; the application hands its fields, decoded, as a
//! JSON object (Python's `dict(await request.form())`), each a text. A
//! field of another type, which only a payload the application built
//! otherwise holds, is read as Python reads it where what is given can hold
//! it (`NumMedia` as Python's `int()` reads it, a field the message's
//! metadata copies as it is) and refused where it cannot: `From`, `To`,
//! `Body`, `MessageSid` and a picture's URL and type, which a
//! [`WebhookMeta`] and a message hold as texts, where Python's dataclass
//! keeps any value.

use std::collections::BTreeMap;

use roomkit::RoomKitError;
use roomkit::providers::sms::WebhookMeta;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_core::rules::python_repr;
use serde_json::Value;

/// The provider's name a meta carries.
const TWILIO: &str = "twilio";

/// The most pictures a webhook is read for, whatever its `NumMedia` says.
const MOST_MEDIA: u8 = 20;

/// The message a Twilio webhook brings, received on `channel_id`: Python's
/// `parse_twilio_webhook(payload, channel_id)`. `payload` is the webhook's
/// form, its fields decoded.
///
/// The message is from `From`, its content `Body` and the pictures
/// (`NumMedia`, `MediaUrl<i>`, `MediaContentType<i>`), its external id, its
/// idempotency key and its provider's id `MessageSid`, its raw payload the
/// whole form; its metadata `to`, `account_sid` and `num_media` as the form
/// writes them, then `from_city`, `from_state` and `from_country`, `null`
/// where the form has none. Check the webhook's signature
/// ([`TwilioSms::verify_signature`](crate::TwilioSms::verify_signature))
/// first: the endpoint is public, and a forged payload reads as well as
/// Twilio's.
///
/// # Errors
///
/// [`RoomKitError::Value`] for a `NumMedia` Python's `int()` refuses, and
/// for a field that holds no text where the message holds one (`From`,
/// `Body`, `MessageSid`, a picture's URL or type); a `Body` Python reads as
/// false (`null`, `0`) is no text beside pictures, which it leaves
/// uncaptioned. [`RoomKitError::Type`] for a `NumMedia` that is `null`, a
/// list or an object.
pub fn parse_twilio_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<InboundMessage, RoomKitError> {
    let extra = [
        ("from_city", "FromCity", Value::Null),
        ("from_state", "FromState", Value::Null),
        ("from_country", "FromCountry", Value::Null),
    ];
    parsed(payload, channel_id, extra)
}

/// The message a Twilio webhook of an RCS message brings, received on
/// `channel_id`: Python's `parse_twilio_rcs_webhook(payload, channel_id)`.
///
/// It is read as [`parse_twilio_webhook`] reads a message, its metadata
/// `to`, `account_sid` and `num_media` as the form writes them, then
/// `channel`, the channel Twilio says carried it (`rcs` where the form has
/// none), and `messaging_service_sid` (an empty text for none). Check the
/// webhook's signature
/// ([`TwilioRcs::verify_signature`](crate::TwilioRcs::verify_signature))
/// first.
///
/// # Errors
///
/// As [`parse_twilio_webhook`]'s.
pub fn parse_twilio_rcs_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<InboundMessage, RoomKitError> {
    let extra = [
        ("channel", "Channel", Value::from("rcs")),
        (
            "messaging_service_sid",
            "MessagingServiceSid",
            Value::from(""),
        ),
    ];
    parsed(payload, channel_id, extra)
}

/// What Python's `parse_twilio_payload(payload, channel_id,
/// extra_metadata=...)` reads: the message, its metadata `to`,
/// `account_sid` and `num_media`, then each of `extra`, a key of the
/// metadata, the field of the form it copies as written, and what it holds
/// where the form has none.
fn parsed<const N: usize>(
    payload: &Metadata,
    channel_id: &ChannelId,
    extra: [(&str, &str, Value); N],
) -> Result<InboundMessage, RoomKitError> {
    let media_urls = media_of(payload)?;
    let body = body_of(payload, !media_urls.is_empty())?;
    let sender = text_of(payload, "From")?;
    let external_id = optional_text_of(payload, "MessageSid")?;
    let meta = WebhookMeta::new(TWILIO, sender, "", body, external_id, None, payload.clone());
    let mut message = WebhookMeta { media_urls, ..meta }.to_inbound(channel_id)?;
    let as_written = |field: &str, absent: Value| payload.get(field).cloned().unwrap_or(absent);
    let read = [
        ("to", "To", Value::from("")),
        ("account_sid", "AccountSid", Value::from("")),
        ("num_media", "NumMedia", Value::from("0")),
    ];
    message.metadata = read
        .into_iter()
        .chain(extra)
        .map(|(key, field, absent)| (key.to_owned(), as_written(field, absent)))
        .collect();
    Ok(message)
}

/// What a Twilio webhook says, normalized: Python's
/// `extract_twilio_meta(payload)`. Its sender is `From`, its recipient
/// `To`, its text `Body`, each an empty text where the form has none; its
/// external id `MessageSid`; its pictures as [`parse_twilio_webhook`] reads
/// them; its raw payload the whole form. It has no timestamp, direction or
/// event type: Twilio's webhook names none, so a status callback reads as
/// a message received.
///
/// # Errors
///
/// As [`parse_twilio_webhook`]'s, `To` and a `Body` beside pictures
/// included: a meta holds them as texts.
pub fn extract_twilio_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
    let media_urls = media_of(payload)?;
    let meta = WebhookMeta::new(
        TWILIO,
        text_of(payload, "From")?,
        text_of(payload, "To")?,
        text_of(payload, "Body")?,
        optional_text_of(payload, "MessageSid")?,
        None,
        payload.clone(),
    );
    Ok(WebhookMeta { media_urls, ..meta })
}

/// The pictures `payload` names, as Python's readers list them: for each of
/// the first `NumMedia` (at most twenty), its `MediaUrl<i>` where Python
/// reads it as true, with its `MediaContentType<i>`, `None` where the form
/// has none.
fn media_of(payload: &Metadata) -> Result<Vec<BTreeMap<String, Option<String>>>, RoomKitError> {
    let count = media_count(payload.get("NumMedia"))?;
    let mut media = Vec::new();
    for at in 0..count {
        let url_field = format!("MediaUrl{at}");
        let url = match payload.get(&url_field) {
            Some(Value::String(url)) if !url.is_empty() => url.clone(),
            Some(value) if truthy(value) => return Err(no_text(&url_field)),
            _ => continue,
        };
        let mime_type = optional_text_of(payload, &format!("MediaContentType{at}"))?;
        media.push(BTreeMap::from([
            ("url".to_owned(), Some(url)),
            ("mime_type".to_owned(), mime_type),
        ]));
    }
    Ok(media)
}

/// How many pictures a `NumMedia` names, as Python's `min(int(value), 20)`
/// reads it, none below one: `0` where the form has none; a text of ASCII
/// digits, its sign and single underscores between them, white space
/// around; a number, a float cut to its integer; `true` as one.
fn media_count(value: Option<&Value>) -> Result<usize, RoomKitError> {
    let not_a_number = |class: &str| {
        RoomKitError::Type(format!(
            "int() argument must be a string, a bytes-like object or a real number, not \
             '{class}'"
        ))
    };
    let most = usize::from(MOST_MEDIA);
    match value {
        None | Some(Value::Bool(false)) => Ok(0),
        Some(Value::Bool(true)) => Ok(1),
        Some(Value::String(text)) => count_of_text(text).ok_or_else(|| {
            RoomKitError::Value(format!(
                "invalid literal for int() with base 10: {}",
                python_repr(text)
            ))
        }),
        Some(Value::Number(number)) => Ok(match (number.as_i64(), number.as_u64()) {
            (Some(count), _) => usize::try_from(count.clamp(0, i64::from(MOST_MEDIA))).unwrap_or(0),
            (None, Some(_)) => most,
            (None, None) => {
                let cut = number.as_f64().unwrap_or_default().trunc();
                let mut counts = (0..=MOST_MEDIA).rev();
                counts
                    .find(|count| f64::from(*count) <= cut)
                    .map_or(0, usize::from)
            }
        }),
        Some(Value::Null) => Err(not_a_number("NoneType")),
        Some(Value::Array(_)) => Err(not_a_number("list")),
        Some(Value::Object(_)) => Err(not_a_number("dict")),
    }
}

/// How many pictures `text` names, as Python's `int()` reads a text, none
/// below one and twenty at most; `None` for a text it refuses.
fn count_of_text(text: &str) -> Option<usize> {
    let space =
        |character: char| character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character);
    let text = text.trim_matches(space);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let mut groups = digits.split('_');
    let grouped =
        groups.all(|group| !group.is_empty() && group.bytes().all(|b| b.is_ascii_digit()));
    if !grouped {
        return None;
    }
    if negative {
        return Some(0);
    }
    let digits = digits.bytes().filter(u8::is_ascii_digit);
    let value = digits.fold(0_u64, |value, digit| {
        value
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'))
    });
    Some(usize::try_from(value.min(u64::from(MOST_MEDIA))).unwrap_or(0))
}

/// The text of the message's `Body`, as Python's content builder takes it:
/// a text as it is, none as an empty one. Any other value is refused, as
/// Python's `TextContent` and a caption refuse it, unless the message has
/// pictures (`with_pictures`) and Python reads the value as false, which
/// leaves them uncaptioned.
fn body_of(payload: &Metadata, with_pictures: bool) -> Result<String, RoomKitError> {
    match payload.get("Body") {
        None => Ok(String::new()),
        Some(Value::String(body)) => Ok(body.clone()),
        Some(other) if with_pictures && !truthy(other) => Ok(String::new()),
        Some(_) => Err(no_text("Body")),
    }
}

/// The text of `field`, an empty one where the form has none.
fn text_of(payload: &Metadata, field: &str) -> Result<String, RoomKitError> {
    match payload.get(field) {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(no_text(field)),
    }
}

/// The text of `field`, `None` where the form has none or `null`.
fn optional_text_of(payload: &Metadata, field: &str) -> Result<Option<String>, RoomKitError> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(no_text(field)),
    }
}

/// The refusal of a field that holds no text where one is read.
fn no_text(field: &str) -> RoomKitError {
    RoomKitError::Value(format!("Twilio's {field} is no text"))
}

/// Whether `value` is true as Python's truth reads a JSON value: `false`,
/// `null`, zero and an empty text, list or object are not.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// What Python's `min(int(value), 20)` gives, and what it refuses.
    #[test]
    fn a_count_of_pictures_is_read_as_python_s_int_reads_it() {
        let count = |value: Value| media_count(Some(&value)).ok();
        assert_eq!(count(json!(" 1 ")), Some(1));
        assert_eq!(count(json!("+2")), Some(2));
        assert_eq!(count(json!("1_0")), Some(10));
        assert_eq!(count(json!("-1")), Some(0));
        assert_eq!(count(json!("99999999999999999999999")), Some(20));
        assert_eq!(count(json!(3)), Some(3));
        assert_eq!(count(json!(2.9)), Some(2));
        assert_eq!(count(json!(true)), Some(1));
        for refused in [
            json!("one"),
            json!("1.0"),
            json!("1__0"),
            json!("_1"),
            json!(""),
            json!(null),
        ] {
            assert_eq!(count(refused.clone()), None, "{refused}");
        }
        assert_eq!(media_count(None).ok(), Some(0));
    }
}
