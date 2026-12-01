//! What a caller posts to an application's webhook endpoint, read as
//! Python's `parse_http_webhook` reads it: one message, from `sender_id`,
//! of the text `body`.
//!
//! Where Python's reader raises (a `KeyError` for no sender, pydantic's
//! `ValidationError` for a member of another type), this fails, in its own
//! words.

use roomkit::RoomKitError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, TextContent};
use serde_json::Value;

/// The message a caller's JSON brings, received on `channel_id`: Python's
/// `parse_http_webhook(payload, channel_id)`. It is from `sender_id`, its
/// content the text `body` (empty where there is none); `external_id`, where
/// there is one, is its external id, its provider's id and its idempotency
/// key (a blank one names none); `metadata` is its metadata; its raw payload
/// is the payload itself, every member kept. The endpoint is the
/// application's: check who posts to it before reading what is posted.
///
/// ```
/// use roomkit_core::model::{ChannelId, Metadata};
/// use roomkit_providers_webhook::parse_http_webhook;
/// use serde_json::json;
///
/// let payload: Metadata = serde_json::from_value(json!({
///     "sender_id": "user-123",
///     "body": "Hello!",
///     "external_id": "msg-456",
/// }))?;
/// let message = parse_http_webhook(&payload, &ChannelId::new("http-main")?)?;
/// assert_eq!(message.sender_id, "user-123");
/// assert_eq!(message.idempotency_key.as_deref(), Some("msg-456"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// What Python's reader refuses: no `sender_id`, or one that is no text; a
/// `body` or an `external_id` present and no text (`null` is none for an
/// `external_id`, and no text for a `body`); `metadata` present and no
/// object.
pub fn parse_http_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<InboundMessage, RoomKitError> {
    let sender_id = match payload.get("sender_id") {
        None => return Err(refused("the webhook's payload has no sender_id")),
        Some(Value::String(sender)) => sender.clone(),
        Some(_) => return Err(refused("the webhook's sender_id is no text")),
    };
    let body = match payload.get("body") {
        None => String::new(),
        Some(Value::String(body)) => body.clone(),
        Some(_) => return Err(refused("the webhook's body is no text")),
    };
    let external_id = match payload.get("external_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(refused("the webhook's external_id is no text")),
    };
    let metadata = match payload.get("metadata") {
        None => Metadata::new(),
        Some(Value::Object(metadata)) => metadata.clone(),
        Some(_) => return Err(refused("the webhook's metadata is no object")),
    };
    let mut inbound = InboundMessage::new(channel_id.clone(), sender_id, TextContent::new(body));
    // A blank id names no message: Python's model reads a blank
    // idempotency key as none (RFC §13.4), its id fields as written.
    inbound.idempotency_key = roomkit_core::rules::idempotency::key(external_id.clone());
    inbound.provider_message_id.clone_from(&external_id);
    inbound.external_id = external_id;
    inbound.metadata = metadata;
    inbound.raw_payload.clone_from(payload);
    Ok(inbound)
}

fn refused(said: &str) -> RoomKitError {
    RoomKitError::Value(said.to_owned())
}
