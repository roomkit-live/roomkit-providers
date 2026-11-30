//! VoiceMeUp's webhook of a message received, read as Python reads it: the
//! message it brings (Python's `_build_inbound_message`, which
//! [`VoiceMeUpSms::parse_inbound`](crate::VoiceMeUpSms::parse_inbound)
//! gives for a webhook it does not keep) and what it says, normalized
//! (`extract_voicemeup_meta`).
//!
//! VoiceMeUp posts a JSON object, which the application hands as it is. A
//! field of another type than VoiceMeUp writes is read as Python reads it
//! where what is given can hold it (a field the message's metadata copies
//! as it is, a time that is no text read as none) and refused where it
//! cannot: `source_number`, `destination_number`, `message`, `sms_hash`
//! and a picture's URL and type, which a [`WebhookMeta`] and a message hold
//! as texts, where Python's dataclass keeps any value.

use std::collections::BTreeMap;

use roomkit::RoomKitError;
use roomkit::providers::sms::WebhookMeta;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, Timestamp};
use serde_json::Value;

use crate::provider::truthy;

/// The provider's name a meta carries.
const VOICEMEUP: &str = "voicemeup";

/// The fields a picture's URL is read from, in Python's order.
pub(crate) const URL_FIELDS: [&str; 2] = ["attachment", "attachment_url"];

/// The fields a picture's type is read from, in Python's order.
pub(crate) const TYPE_FIELDS: [&str; 2] = ["attachment_mime_type", "attachment_type"];

/// What a VoiceMeUp webhook says, normalized: Python's
/// `extract_voicemeup_meta(payload)`. Its sender is `source_number`, its
/// recipient `destination_number`, its text `message`, each an empty text
/// where the webhook has none; its external id `sms_hash`; its time
/// `datetime_transmission`; its picture as the message's
/// ([`VoiceMeUpSms::parse_inbound`](crate::VoiceMeUpSms::parse_inbound)),
/// the wrapper of a split MMS included, which only `parse_inbound` joins to
/// its picture; its raw payload the whole webhook. It has no direction or
/// event type: a webhook of an outbound message reads as a message
/// received, as Python's does.
///
/// The time is an instant, as the core's meta holds it: a text that reads
/// as an ISO 8601 time once each `Z` is written `+00:00`, a time of no
/// zone, which VoiceMeUp writes, read as UTC; none for anything else, as
/// Python's reader suppresses what its reading raises. Python keeps the
/// time as written, its offset or its lack of a zone.
///
/// # Errors
///
/// [`RoomKitError::Value`] for a field that holds no text where the meta
/// holds one: `source_number`, `destination_number`, `message` (`null`
/// included), `sms_hash`, a picture's URL or type.
pub fn extract_voicemeup_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
    let media_urls = media_of(payload)?;
    let meta = WebhookMeta::new(
        VOICEMEUP,
        text_of(payload, "source_number")?,
        text_of(payload, "destination_number")?,
        text_of(payload, "message")?,
        optional_text_of(payload, "sms_hash")?,
        timestamp_of(payload.get("datetime_transmission")),
        payload.clone(),
    );
    Ok(WebhookMeta { media_urls, ..meta })
}

/// The message a VoiceMeUp webhook brings, received on `channel_id`:
/// Python's `_build_inbound_message(payload, channel_id)`. The message is
/// from `source_number`, its content `message` and the picture
/// (`attachment` or `attachment_url`, its type `attachment_mime_type` or
/// `attachment_type`), its external id, its idempotency key and its
/// provider's id `sms_hash`, its raw payload the whole webhook; its
/// metadata `destination_number`, `direction` and `datetime_transmission`
/// as the webhook writes them (an empty text, `inbound` and an empty text
/// where it has none), then whether it has a picture.
pub(crate) fn inbound_message(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<InboundMessage, RoomKitError> {
    let media_urls = media_of(payload)?;
    let has_attachment = !media_urls.is_empty();
    let body = body_of(payload, has_attachment)?;
    let sender = text_of(payload, "source_number")?;
    let external_id = optional_text_of(payload, "sms_hash")?;
    let meta = WebhookMeta::new(
        VOICEMEUP,
        sender,
        "",
        body,
        external_id,
        None,
        payload.clone(),
    );
    let mut message = WebhookMeta { media_urls, ..meta }.to_inbound(channel_id)?;
    let as_written = |field: &str, absent: &str| {
        let value = payload.get(field).cloned();
        value.unwrap_or_else(|| Value::from(absent))
    };
    message.metadata = Metadata::from_iter([
        (
            "destination_number".to_owned(),
            as_written("destination_number", ""),
        ),
        ("direction".to_owned(), as_written("direction", "inbound")),
        (
            "datetime_transmission".to_owned(),
            as_written("datetime_transmission", ""),
        ),
        ("has_attachment".to_owned(), Value::from(has_attachment)),
    ]);
    Ok(message)
}

/// `payload.get(first) or payload.get(second)`, as Python's `or` takes it:
/// the first field's value where Python reads it as true, else the
/// second's, whatever it is; with the field it was read from.
pub(crate) fn either<'a>(
    payload: &'a Metadata,
    [first, second]: [&'static str; 2],
) -> (&'static str, Option<&'a Value>) {
    match payload.get(first) {
        Some(value) if truthy(value) => (first, Some(value)),
        _ => (second, payload.get(second)),
    }
}

/// The picture `payload` names, as Python's readers list it: its URL where
/// Python reads it as true, with its type, `None` where the webhook has
/// none.
fn media_of(payload: &Metadata) -> Result<Vec<BTreeMap<String, Option<String>>>, RoomKitError> {
    let url = match either(payload, URL_FIELDS) {
        (_, Some(Value::String(url))) if !url.is_empty() => url.clone(),
        (field, Some(value)) if truthy(value) => return Err(no_text(field)),
        _ => return Ok(Vec::new()),
    };
    let mime_type = match either(payload, TYPE_FIELDS) {
        (_, None | Some(Value::Null)) => None,
        (_, Some(Value::String(mime_type))) => Some(mime_type.clone()),
        (field, Some(_)) => return Err(no_text(field)),
    };
    Ok(vec![BTreeMap::from([
        ("url".to_owned(), Some(url)),
        ("mime_type".to_owned(), mime_type),
    ])])
}

/// When the message was sent, as Python's reader takes
/// `datetime_transmission`: a text that reads as an ISO 8601 time once
/// each `Z` is written `+00:00`, a time of no zone read as UTC, as the core
/// reads Python's; none for anything else, as Python's reader suppresses
/// what its reading raises. The instant is held in UTC: an offset is not
/// kept.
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

/// The text of the message's `message`, as Python's content builder takes
/// it: a text as it is, none as an empty one. Any other value is refused,
/// as Python's `TextContent` and a caption refuse it, unless the message
/// has a picture (`with_picture`) and Python reads the value as false,
/// which leaves it uncaptioned.
fn body_of(payload: &Metadata, with_picture: bool) -> Result<String, RoomKitError> {
    match payload.get("message") {
        None => Ok(String::new()),
        Some(Value::String(body)) => Ok(body.clone()),
        Some(other) if with_picture && !truthy(other) => Ok(String::new()),
        Some(_) => Err(no_text("message")),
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
pub(crate) fn no_text(field: &str) -> RoomKitError {
    RoomKitError::Value(format!("VoiceMeUp's {field} is no text"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{VoiceMeUpConfig, VoiceMeUpSms};

    /// What Python gives of an `attachment` and an `attachment_mime_type`
    /// that are empty beside the legacy fields: its `or` takes the legacy
    /// ones, for the picture, for its type and for a wrapper.
    #[test]
    fn an_empty_attachment_gives_way_to_the_legacy_fields_as_in_python() {
        let payload = |value: Value| -> Metadata { serde_json::from_value(value).unwrap() };
        let legacy = "https://clients.voicemeup.com/file/legacy.jpg";
        let picture = payload(json!({
            "sms_hash": "h1",
            "source_number": "14188050723",
            "message": "",
            "attachment": "",
            "attachment_url": legacy,
            "attachment_mime_type": "",
            "attachment_type": "image/png",
        }));
        let meta = extract_voicemeup_meta(&picture).unwrap();
        let media = serde_json::to_value(&meta.media_urls).unwrap();
        assert_eq!(media, json!([{"url": legacy, "mime_type": "image/png"}]));
        let config = VoiceMeUpConfig::new("desk", "placeholder-not-a-key", "+15145551234");
        let provider = VoiceMeUpSms::new(config).unwrap();
        let channel = ChannelId::new("sms-main").unwrap();
        let message = provider.parse_inbound(&picture, &channel).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&message.content).unwrap(),
            json!({
                "type": "media",
                "url": legacy,
                "mime_type": "image/png",
                "filename": null,
                "size_bytes": null,
                "caption": null,
            })
        );
        assert_eq!(message.metadata["has_attachment"], json!(true));
        let wrapper = payload(json!({
            "sms_hash": "h1",
            "source_number": "14188050723",
            "message": "Look at this photo!",
            "attachment": "",
            "attachment_url": "https://clients.voicemeup.com/file/c3efc8a3.mms.htm",
            "attachment_mime_type": "",
            "attachment_type": "text/html",
        }));
        assert!(
            provider
                .parse_inbound(&wrapper, &channel)
                .unwrap()
                .is_none()
        );
    }
}
