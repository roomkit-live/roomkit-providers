//! What a Telnyx webhook of an RCS message brings, read as Python's
//! `parse_telnyx_rcs_webhook` reads it.
//!
//! A webhook is the JSON object Telnyx posts: its event under `data`, the
//! event's type (`event_type`) and the message under `data.payload`, its
//! direction, its sender (`from.phone_number`), its agent (`to.agent_id`,
//! `to.agent_name`), its text, its `id`, when it was received
//! (`received_at`), its pictures (`media`, each a `url` and a
//! `content_type`), a file the user sent (`user_file.payload`, its
//! `file_uri` and `mime_type`), a suggestion's response and a location.
//! Python's reader takes an absent member as empty, where its SMS reader
//! refuses it; where it raises, this fails, in its own words.

use std::collections::BTreeMap;

use roomkit::RoomKitError;
use roomkit::providers::sms::WebhookMeta;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use serde_json::{Map, Value};

use crate::ParseTelnyxWebhookOptions;
use crate::webhook::{
    TELNYX, body_of, media_of, optional_text, refused, refused_unless_inbound, text_or_empty,
    truthy,
};

/// The message a Telnyx webhook of an RCS message brings: Python's
/// `parse_telnyx_rcs_webhook(payload, channel_id, *, strict=True)`. Its
/// sender is `from.phone_number`; its content the text, the pictures and
/// the file the user sent, as `RoomKit` builds an inbound message's
/// content; its id, the provider's message id and its idempotency key the
/// message's `id`; its metadata `agent_id`, `agent_name`, `received_at`,
/// `type` (`RCS` where it names none), `suggestion_response` and
/// `location` as written; its raw payload the whole webhook. Check the
/// webhook's signature
/// ([`TelnyxRcs::verify_signature`](crate::TelnyxRcs::verify_signature))
/// first.
///
/// # Errors
///
/// When `options.strict`, a webhook that is no inbound message, in
/// Python's words; and what Python's reader refuses: `data`, `payload`,
/// `from`, `to` or `user_file` that is present and no object, `media` that
/// is no list of objects, a sender, an id, a picture's or a file's URL or
/// type, or a text, that is no text where one is read.
pub fn parse_telnyx_rcs_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
    options: ParseTelnyxWebhookOptions,
) -> Result<InboundMessage, RoomKitError> {
    if options.strict {
        refused_unless_inbound(payload)?;
    }
    let empty = Map::new();
    let event = present_object(payload.get("data"), "data", &empty)?;
    let message = present_object(event.get("payload"), "data.payload", &empty)?;
    let mut media_urls = media_of(message)?;
    media_urls.extend(user_file_of(message)?);
    let body = body_of(message, !media_urls.is_empty())?;
    let from = present_object(message.get("from"), "from", &empty)?;
    let sender = text_or_empty(from.get("phone_number"), "from.phone_number")?;
    let to = present_object(message.get("to"), "to", &empty)?;
    let id = optional_text(message.get("id"), "id")?;
    let meta = WebhookMeta::new(TELNYX, sender, "", body, id, None, payload.clone());
    let mut inbound = WebhookMeta { media_urls, ..meta }.to_inbound(channel_id)?;
    let as_written = |members: &Map<String, Value>, key: &str, absent: Value| {
        members.get(key).cloned().unwrap_or(absent)
    };
    inbound.metadata = Metadata::from_iter([
        (
            "agent_id".to_owned(),
            as_written(to, "agent_id", Value::from("")),
        ),
        (
            "agent_name".to_owned(),
            as_written(to, "agent_name", Value::from("")),
        ),
        (
            "received_at".to_owned(),
            as_written(message, "received_at", Value::Null),
        ),
        (
            "type".to_owned(),
            as_written(message, "type", Value::from("RCS")),
        ),
        (
            "suggestion_response".to_owned(),
            as_written(message, "suggestion_response", Value::Null),
        ),
        (
            "location".to_owned(),
            as_written(message, "location", Value::Null),
        ),
    ]);
    Ok(inbound)
}

/// The object `value` holds, `empty` where it is absent, as Python's
/// `.get(key, {})` reads it: anything else is refused, as Python's next
/// `.get` raises on it.
fn present_object<'a>(
    value: Option<&'a Value>,
    at: &str,
    empty: &'a Map<String, Value>,
) -> Result<&'a Map<String, Value>, RoomKitError> {
    match value {
        None => Ok(empty),
        Some(Value::Object(members)) => Ok(members),
        Some(_) => Err(refused(&format!("Telnyx's {at} is no object"))),
    }
}

/// The file the user sent, as Python reads `user_file.payload`: where
/// Python reads the payload as true, its `file_uri`, where Python reads it
/// as true, with its `mime_type`, `None` where it names none.
fn user_file_of(
    message: &Map<String, Value>,
) -> Result<Option<BTreeMap<String, Option<String>>>, RoomKitError> {
    let empty = Map::new();
    let user_file = present_object(message.get("user_file"), "user_file", &empty)?;
    let file = match user_file.get("payload") {
        None => return Ok(None),
        Some(file) if !truthy(file) => return Ok(None),
        Some(Value::Object(file)) => file,
        Some(_) => return Err(refused("Telnyx's user_file.payload is no object")),
    };
    let uri = match file.get("file_uri") {
        Some(Value::String(uri)) if !uri.is_empty() => uri.clone(),
        Some(value) if truthy(value) => return Err(refused("Telnyx's file_uri is no text")),
        _ => return Ok(None),
    };
    let mime_type = optional_text(file.get("mime_type"), "mime_type")?;
    Ok(Some(BTreeMap::from([
        ("url".to_owned(), Some(uri)),
        ("mime_type".to_owned(), mime_type),
    ])))
}
