//! What a Messenger webhook brings, read as Python's
//! `parse_messenger_webhook` reads it: the messages of each
//! `entry[].messaging[]` that carries a `message.text`, delivery and read
//! receipts, postbacks and messages of no text skipped.
//!
//! Python's reader takes an absent member as empty; where it raises on a
//! member of another type, this fails, in its own words.

use roomkit::RoomKitError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, TextContent};
use serde_json::{Map, Value};

/// The messages a Messenger webhook brings, received on `channel_id`:
/// Python's `parse_messenger_webhook(payload, channel_id)`. Each is from
/// its event's `sender.id`, its content `message.text`, its external id,
/// its provider's id and its idempotency key `message.mid`; its metadata
/// `recipient_id` and `timestamp` as written (an empty text and `0` where
/// the event has none); its raw payload the messaging event itself. Check
/// the webhook's signature
/// ([`FacebookMessenger`](crate::FacebookMessenger)'s `verify_signature`)
/// first: the endpoint is public, and a forged payload reads as well as
/// Facebook's.
///
/// # Errors
///
/// What Python's reader refuses: entries, an entry, its `messaging`, an
/// event, its `sender` or `recipient` that is present and of no shape
/// Python reads; a `message` that holds `text` and is no object; a text, a
/// sender's id or a `mid` that is no text where the message holds one.
pub fn parse_messenger_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<Vec<InboundMessage>, RoomKitError> {
    let mut messages = Vec::new();
    for entry in items_of(payload.get("entry"), "entry")? {
        let entry = object_of(Some(entry), "an entry")?;
        for event in items_of(entry.get("messaging"), "messaging")? {
            let event = object_of(Some(event), "a messaging event")?;
            if let Some(message) = message_of(event, channel_id)? {
                messages.push(message);
            }
        }
    }
    Ok(messages)
}

/// The message `event` brings, received on `channel_id`, or none where it
/// carries no `message.text`.
fn message_of(
    event: &Map<String, Value>,
    channel_id: &ChannelId,
) -> Result<Option<InboundMessage>, RoomKitError> {
    let Some(message) = event.get("message").filter(|message| !message.is_null()) else {
        return Ok(None);
    };
    let message = match message {
        Value::Object(message) if message.contains_key("text") => message,
        Value::Object(_) => return Ok(None),
        // Python's `"text" not in message`: a text holds it as a part, a
        // list as an item; either is then indexed by a name, and raises.
        Value::String(text) if !text.contains("text") => return Ok(None),
        Value::Array(items) if !items.contains(&Value::from("text")) => return Ok(None),
        Value::String(_) | Value::Array(_) | Value::Number(_) | Value::Bool(_) | Value::Null => {
            return Err(refused("Messenger's message is no object"));
        }
    };
    let Some(Value::String(text)) = message.get("text") else {
        return Err(refused("Messenger's message.text is no text"));
    };
    let sender = object_of_or_empty(event.get("sender"), "sender")?;
    let sender_id = match sender.get("id") {
        None => String::new(),
        Some(Value::String(id)) => id.clone(),
        Some(_) => return Err(refused("Messenger's sender.id is no text")),
    };
    let mid = match message.get("mid") {
        None | Some(Value::Null) => None,
        Some(Value::String(mid)) => Some(mid.clone()),
        Some(_) => return Err(refused("Messenger's message.mid is no text")),
    };
    let recipient = object_of_or_empty(event.get("recipient"), "recipient")?;
    let recipient_id = recipient
        .get("id")
        .cloned()
        .unwrap_or_else(|| Value::from(""));
    let timestamp = event
        .get("timestamp")
        .cloned()
        .unwrap_or_else(|| Value::from(0));
    let mut inbound = InboundMessage::new(channel_id.clone(), sender_id, TextContent::new(text));
    // A blank id names no message: Python's model reads a blank
    // idempotency key as none (RFC §13.4), its id fields as written.
    inbound.idempotency_key = mid.clone().filter(|mid| !mid.trim().is_empty());
    inbound.external_id.clone_from(&mid);
    inbound.provider_message_id = mid;
    inbound.metadata = Metadata::from_iter([
        ("recipient_id".to_owned(), recipient_id),
        ("timestamp".to_owned(), timestamp),
    ]);
    inbound.raw_payload.clone_from(event);
    Ok(Some(inbound))
}

/// The items Python's `for item in value` reads of a member that is
/// absent as empty: a list's items; nothing for an empty text or object.
fn items_of<'a>(value: Option<&'a Value>, at: &str) -> Result<&'a [Value], RoomKitError> {
    match value {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(Value::String(text)) if text.is_empty() => Ok(&[]),
        Some(Value::Object(members)) if members.is_empty() => Ok(&[]),
        Some(_) => Err(refused(&format!("Messenger's {at} is no list"))),
    }
}

/// The object `value` holds, `what` naming it for a refusal.
fn object_of<'a>(
    value: Option<&'a Value>,
    what: &str,
) -> Result<&'a Map<String, Value>, RoomKitError> {
    match value {
        Some(Value::Object(members)) => Ok(members),
        _ => Err(refused(&format!("{what} of Messenger's is no object"))),
    }
}

/// The object a member holds, an empty one where it is absent, as Python's
/// `.get(key, {})` reads it.
fn object_of_or_empty<'a>(
    value: Option<&'a Value>,
    at: &str,
) -> Result<&'a Map<String, Value>, RoomKitError> {
    static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
    match value {
        None => Ok(&EMPTY),
        Some(Value::Object(members)) => Ok(members),
        Some(_) => Err(refused(&format!("Messenger's {at} is no object"))),
    }
}

/// A refusal of the webhook, in these words.
fn refused(said: &str) -> RoomKitError {
    RoomKitError::Value(said.to_owned())
}
