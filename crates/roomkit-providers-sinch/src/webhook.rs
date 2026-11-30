//! What a Sinch webhook brings, read as Python's `parse_sinch_webhook` and
//! `extract_sinch_meta` read it: the message received, and what the
//! webhook says, normalized as `RoomKit`'s `WebhookMeta`.
//!
//! A webhook is the JSON object Sinch posts: the sender (`from`), the
//! recipient (`to`), the text (`body`), the batch's `id`, when it was
//! received (`received_at`), and the pictures of an MMS (`media`, each a
//! `url` and a `mimeType`). Where Python's readers raise, these fail, in
//! their own words.

use std::collections::BTreeMap;

use roomkit::RoomKitError;
use roomkit::providers::sms::WebhookMeta;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, Timestamp};
use serde_json::Value;

/// The provider a webhook's meta names.
const SINCH: &str = "sinch";

/// The message a Sinch webhook brings: Python's
/// `parse_sinch_webhook(payload, channel_id)`. Its sender is `from`, with a
/// `+` before a number of ASCII digits alone, as Sinch writes an MSISDN
/// without it; its content the text (`body`) and the pictures, as
/// `RoomKit` builds an inbound message's content; its id, the provider's
/// message id and its idempotency key the batch's `id`; its metadata the
/// recipient (`to`, an empty text where the webhook has none),
/// `received_at`, `operator_id` and `client_reference` as written; its raw
/// payload the whole webhook.
///
/// # Errors
///
/// A field Python's reader refuses: `media` that is no list or holds
/// something other than objects, a picture's URL or type that is no text,
/// a sender or an id that is no text, a text that is none of a message
/// with no picture.
pub fn parse_sinch_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<InboundMessage, RoomKitError> {
    let media_urls = media_of(payload)?;
    let body = body_of(payload, !media_urls.is_empty())?;
    let sender = text_of(payload, "from")?;
    let sender = if !sender.is_empty() && sender.bytes().all(|byte| byte.is_ascii_digit()) {
        format!("+{sender}")
    } else {
        sender
    };
    let external_id = optional_text_of(payload, "id")?;
    let meta = WebhookMeta::new(SINCH, sender, "", body, external_id, None, payload.clone());
    let mut message = WebhookMeta { media_urls, ..meta }.to_inbound(channel_id)?;
    let as_written = |field: &str| payload.get(field).cloned().unwrap_or(Value::Null);
    let to = payload
        .get("to")
        .cloned()
        .unwrap_or_else(|| Value::from(""));
    message.metadata = Metadata::from_iter([
        ("to".to_owned(), to),
        ("received_at".to_owned(), as_written("received_at")),
        ("operator_id".to_owned(), as_written("operator_id")),
        (
            "client_reference".to_owned(),
            as_written("client_reference"),
        ),
    ]);
    Ok(message)
}

/// What a Sinch webhook says, normalized: Python's
/// `extract_sinch_meta(payload)`. Its sender is `from` as written, its
/// recipient `to`, its text `body`, each an empty text where the webhook
/// has none; its external id `id`; its timestamp `received_at` where it
/// reads as an ISO 8601 time, a `Z` read as UTC, else none; its pictures
/// as [`parse_sinch_webhook`] reads them; its raw payload the whole
/// webhook. It has no direction or event type, so a delivery report reads
/// as a message received.
///
/// # Errors
///
/// As [`parse_sinch_webhook`]'s, a text beside pictures included: a meta
/// holds its sender, recipient, text and id as texts.
pub fn extract_sinch_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
    let media_urls = media_of(payload)?;
    let meta = WebhookMeta::new(
        SINCH,
        text_of(payload, "from")?,
        text_of(payload, "to")?,
        text_of(payload, "body")?,
        optional_text_of(payload, "id")?,
        timestamp_of(payload.get("received_at")),
        payload.clone(),
    );
    Ok(WebhookMeta { media_urls, ..meta })
}

/// The pictures `payload` names, as Python's readers list them: each object
/// of `media` whose `url` Python reads as true, with its `mimeType`, `None`
/// where the object has none.
fn media_of(payload: &Metadata) -> Result<Vec<BTreeMap<String, Option<String>>>, RoomKitError> {
    let items = match payload.get("media") {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(refused("Sinch's media is no list")),
    };
    let mut media = Vec::new();
    for item in items {
        let Value::Object(item) = item else {
            return Err(refused("a media of Sinch's is no object"));
        };
        let url = match item.get("url") {
            Some(Value::String(url)) if !url.is_empty() => url.clone(),
            Some(value) if truthy(value) => return Err(refused("a media's url is no text")),
            _ => continue,
        };
        let mime_type = match item.get("mimeType") {
            None | Some(Value::Null) => None,
            Some(Value::String(mime_type)) => Some(mime_type.clone()),
            Some(_) => return Err(refused("a media's mimeType is no text")),
        };
        media.push(BTreeMap::from([
            ("url".to_owned(), Some(url)),
            ("mime_type".to_owned(), mime_type),
        ]));
    }
    Ok(media)
}

/// When a message was received, as Python's reader takes `received_at`:
/// a text that reads as an ISO 8601 time once each `Z` is written
/// `+00:00`, a time of no zone read as UTC, as the core reads Python's;
/// none for anything else, as Python's reader suppresses what its reading
/// raises. The instant is held in UTC: an offset is not kept.
fn timestamp_of(value: Option<&Value>) -> Option<Timestamp> {
    let Some(Value::String(written)) = value else {
        return None;
    };
    let zoned = written.replace('Z', "+00:00");
    zoned
        .parse()
        .ok()
        .or_else(|| format!("{zoned}+00:00").parse().ok())
}

/// The text of the message's `body`, as Python's content builder takes it:
/// a text as it is, none as an empty one. Any other value is refused, as
/// Python's `TextContent` and a caption refuse it, unless the message has
/// pictures (`with_pictures`) and Python reads the value as false, which
/// leaves them uncaptioned.
fn body_of(payload: &Metadata, with_pictures: bool) -> Result<String, RoomKitError> {
    match payload.get("body") {
        None => Ok(String::new()),
        Some(Value::String(body)) => Ok(body.clone()),
        Some(other) if with_pictures && !truthy(other) => Ok(String::new()),
        Some(_) => Err(no_text("body")),
    }
}

/// The text of `field`, an empty one where the webhook has none.
fn text_of(payload: &Metadata, field: &str) -> Result<String, RoomKitError> {
    match payload.get(field) {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(no_text(field)),
    }
}

/// The text of `field`, `None` where the webhook has none or `null`.
fn optional_text_of(payload: &Metadata, field: &str) -> Result<Option<String>, RoomKitError> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(no_text(field)),
    }
}

/// The refusal of a field that holds no text where one is read.
fn no_text(field: &str) -> RoomKitError {
    refused(&format!("Sinch's {field} is no text"))
}

/// A refusal of the webhook, in these words.
fn refused(said: &str) -> RoomKitError {
    RoomKitError::Value(said.to_owned())
}

/// Whether `value` is true as Python's truth reads a JSON value: `false`,
/// `null`, zero and an empty text, list or object are not.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}
