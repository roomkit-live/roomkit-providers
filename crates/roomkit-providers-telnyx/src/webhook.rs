//! What a Telnyx webhook brings, read as Python's `parse_telnyx_webhook`
//! and `extract_telnyx_meta` read it: the message received, and what the
//! webhook says, normalized as `RoomKit`'s `WebhookMeta`.
//!
//! A webhook is the JSON object Telnyx posts: its event under `data`, the
//! event's type (`event_type`) and the message under `data.payload`, its
//! direction, its sender (`from.phone_number`), its recipients (`to`, each
//! a `phone_number`), its text, its `id`, when it was received
//! (`received_at`), and its pictures (`media`, each a `url` and a
//! `content_type`). Where Python's readers raise, these fail, in their own
//! words.

use std::collections::BTreeMap;

use roomkit::RoomKitError;
use roomkit::providers::sms::WebhookMeta;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, Timestamp};
use serde_json::{Map, Value};

/// The provider a webhook's meta names.
pub(crate) const TELNYX: &str = "telnyx";

/// The keywords of [`parse_telnyx_webhook`]: Python's `strict=True`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseTelnyxWebhookOptions {
    /// Whether a webhook that is no inbound message (an event of another
    /// type than `message.received`, or of another direction than
    /// `inbound`) is refused: `true` by default.
    pub strict: bool,
}

impl Default for ParseTelnyxWebhookOptions {
    fn default() -> Self {
        Self { strict: true }
    }
}

/// The message a Telnyx webhook brings: Python's
/// `parse_telnyx_webhook(payload, channel_id, *, strict=True)`. Its sender
/// is `from.phone_number`; its content the text and the pictures, as
/// `RoomKit` builds an inbound message's content; its id, the provider's
/// message id and its idempotency key the message's `id`; its metadata the
/// first recipient's number (`destination_number`) and `received_at` as
/// written; its raw payload the whole webhook.
///
/// # Errors
///
/// When `options.strict`, a webhook that is no inbound message, in
/// Python's words; and what Python's reader refuses: no `data` or no
/// `payload`, a sender, a first recipient or an id it lacks or that is no
/// text, `media` that is no list of objects, a picture's URL or type that
/// is no text, a text that is none of a message with no picture.
pub fn parse_telnyx_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
    options: ParseTelnyxWebhookOptions,
) -> Result<InboundMessage, RoomKitError> {
    if options.strict {
        refused_unless_inbound(payload)?;
    }
    let event = object_at(payload.get("data"), "data")?;
    let message = object_at(event.get("payload"), "data.payload")?;
    let media_urls = media_of(message)?;
    let body = body_of(message, !media_urls.is_empty())?;
    let from = object_at(message.get("from"), "data.payload.from")?;
    let sender = required_text(from.get("phone_number"), "from.phone_number")?;
    let id = required_text(message.get("id"), "data.payload.id")?;
    let Some(Value::Array(recipients)) = message.get("to") else {
        return Err(refused("Telnyx's to is no list of recipients"));
    };
    let first = recipients
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| refused("Telnyx's to has no first recipient"))?;
    let destination = first
        .get("phone_number")
        .cloned()
        .ok_or_else(|| refused("Telnyx's first recipient has no phone_number"))?;
    let meta = WebhookMeta::new(TELNYX, sender, "", body, Some(id), None, payload.clone());
    let mut inbound = WebhookMeta { media_urls, ..meta }.to_inbound(channel_id)?;
    let received_at = message.get("received_at").cloned().unwrap_or(Value::Null);
    inbound.metadata = Metadata::from_iter([
        ("destination_number".to_owned(), destination),
        ("received_at".to_owned(), received_at),
    ]);
    Ok(inbound)
}

/// What a Telnyx webhook says, normalized: Python's
/// `extract_telnyx_meta(payload)`. Its sender is `from.phone_number`, its
/// recipient the first recipient's `phone_number`, its text `text`, each
/// an empty text where the webhook has none; its external id `id`; its
/// timestamp `received_at` where it reads as an ISO 8601 time, else none;
/// its pictures as [`parse_telnyx_webhook`] reads them; its direction and
/// its event type as written; its raw payload the whole webhook. It reads
/// every webhook, a delivery status among them.
///
/// # Errors
///
/// What Python's reader refuses: `data`, `payload` or `from` that is no
/// object, recipients that are no list of objects, `media` that is no list
/// of objects; and a sender, recipient, text, id, direction or event type
/// that is no text, which a meta holds as texts.
pub fn extract_telnyx_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
    let empty = Map::new();
    let event = match payload.get("data") {
        None => &empty,
        Some(value) => object_at(Some(value), "data")?,
    };
    let message = match event.get("payload") {
        None => &empty,
        Some(value) => object_at(Some(value), "data.payload")?,
    };
    let sender = match message.get("from") {
        None => String::new(),
        Some(value) => text_or_empty(object_at(Some(value), "from")?.get("phone_number"), "from")?,
    };
    let recipient = match message.get("to") {
        None => String::new(),
        Some(Value::Array(recipients)) => match recipients.first() {
            None => String::new(),
            Some(Value::Object(first)) => text_or_empty(first.get("phone_number"), "to")?,
            Some(_) => return Err(refused("a recipient of Telnyx's is no object")),
        },
        Some(value) if !truthy(value) => String::new(),
        Some(_) => return Err(refused("Telnyx's to is no list of recipients")),
    };
    let media_urls = media_of(message)?;
    let meta = WebhookMeta::new(
        TELNYX,
        sender,
        recipient,
        text_or_empty(message.get("text"), "text")?,
        optional_text(message.get("id"), "id")?,
        timestamp_of(message.get("received_at")),
        payload.clone(),
    );
    Ok(WebhookMeta {
        media_urls,
        direction: optional_text(message.get("direction"), "direction")?,
        event_type: optional_text(event.get("event_type"), "event_type")?,
        ..meta
    })
}

/// Refuses `payload` unless it is an inbound message, as Python's
/// `_is_telnyx_inbound` reads it: an event of type `message.received`
/// whose message's direction is `inbound`, each written as Python's `str()`
/// writes it.
pub(crate) fn refused_unless_inbound(payload: &Metadata) -> Result<(), RoomKitError> {
    let empty = Map::new();
    let event = match payload.get("data") {
        None => &empty,
        Some(value) => object_at(Some(value), "data")?,
    };
    let message = match event.get("payload") {
        None => &empty,
        Some(value) => object_at(Some(value), "data.payload")?,
    };
    let written = |value: Option<&Value>, absent: &str| match value {
        None => absent.to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => roomkit_providers_client::delivery::python_str(other),
    };
    let event_type = written(event.get("event_type"), "");
    let direction = written(message.get("direction"), "");
    if event_type == "message.received" && direction == "inbound" {
        return Ok(());
    }
    Err(RoomKitError::Value(format!(
        "Not an inbound message (event_type={}, direction={}). Use extract_sms_meta() with \
         meta.is_inbound to filter webhooks.",
        written(event.get("event_type"), "unknown"),
        written(message.get("direction"), "unknown"),
    )))
}

/// The pictures `message` names, as Python's readers list them: each
/// object of `media` whose `url` Python reads as true, with its
/// `content_type`, `None` where the object has none.
pub(crate) fn media_of(
    message: &Map<String, Value>,
) -> Result<Vec<BTreeMap<String, Option<String>>>, RoomKitError> {
    let items = match message.get("media") {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(refused("Telnyx's media is no list")),
    };
    let mut media = Vec::new();
    for item in items {
        let Value::Object(item) = item else {
            return Err(refused("a media of Telnyx's is no object"));
        };
        let url = match item.get("url") {
            Some(Value::String(url)) if !url.is_empty() => url.clone(),
            Some(value) if truthy(value) => return Err(refused("a media's url is no text")),
            _ => continue,
        };
        let mime_type = optional_text(item.get("content_type"), "content_type")?;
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

/// The text of the message's `text`, as Python's content builder takes it:
/// a text as it is, none as an empty one. Any other value is refused, as
/// Python's `TextContent` and a caption refuse it, unless the message has
/// pictures (`with_pictures`) and Python reads the value as false, which
/// leaves them uncaptioned.
pub(crate) fn body_of(
    message: &Map<String, Value>,
    with_pictures: bool,
) -> Result<String, RoomKitError> {
    match message.get("text") {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(other) if with_pictures && !truthy(other) => Ok(String::new()),
        Some(_) => Err(no_text("text")),
    }
}

/// The object `value` holds, `at` naming where for a refusal.
pub(crate) fn object_at<'a>(
    value: Option<&'a Value>,
    at: &str,
) -> Result<&'a Map<String, Value>, RoomKitError> {
    match value {
        Some(Value::Object(members)) => Ok(members),
        None => Err(refused(&format!("Telnyx's webhook has no {at}"))),
        Some(_) => Err(refused(&format!("Telnyx's {at} is no object"))),
    }
}

/// The text `value` holds, which the field `field` must have.
fn required_text(value: Option<&Value>, field: &str) -> Result<String, RoomKitError> {
    match value {
        Some(Value::String(text)) => Ok(text.clone()),
        None => Err(refused(&format!("Telnyx's webhook has no {field}"))),
        Some(_) => Err(no_text(field)),
    }
}

/// The text `value` holds, an empty one where there is none.
pub(crate) fn text_or_empty(value: Option<&Value>, field: &str) -> Result<String, RoomKitError> {
    match value {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(no_text(field)),
    }
}

/// The text `value` holds, `None` where there is none or `null`.
pub(crate) fn optional_text(
    value: Option<&Value>,
    field: &str,
) -> Result<Option<String>, RoomKitError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(no_text(field)),
    }
}

/// The refusal of a field that holds no text where one is read.
pub(crate) fn no_text(field: &str) -> RoomKitError {
    refused(&format!("Telnyx's {field} is no text"))
}

/// A refusal of the webhook, in these words.
pub(crate) fn refused(said: &str) -> RoomKitError {
    RoomKitError::Value(said.to_owned())
}

/// Whether `value` is true as Python's truth reads a JSON value: `false`,
/// `null`, zero and an empty text, list or object are not.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}
