//! What a Telegram webhook brings, read as Python's
//! `roomkit.providers.telegram` reads it (`webhook.py`, `update.py`,
//! `entities.py`): a message's parts before anyone decides who sent it,
//! the messages of an Update, which form an Update took, a button press,
//! and whether a message addresses the bot.
//!
//! None of these readers raises: what they cannot read gives `None` (no
//! message, no form) or an empty value, as Python's give.

mod casefold;
mod mentions;

use roomkit_core::model::{
    ChannelId, EventContent, InboundMessage, Latitude, LocationContent, Longitude, Metadata,
    TextContent,
};
use roomkit_providers_client::delivery::python_str;
use serde_json::{Map, Value};

pub use self::mentions::{entity_text, mentions_bot};

/// The media an update carries a file of, in the order Python looks for
/// them: Telegram nests the file under a key named for its kind.
const MEDIA_FIELDS: [&str; 6] = ["voice", "audio", "video_note", "video", "document", "photo"];

/// The members of a media copied into the metadata where Telegram sends
/// them.
const MEDIA_ATTRS: [&str; 4] = ["duration", "mime_type", "file_name", "file_size"];

/// What a Telegram `message` carries, before anyone decides who sent it:
/// Python's `TelegramMessageParts`.
#[derive(Clone, Debug, PartialEq)]
pub struct TelegramMessageParts {
    /// The text, a media's caption (empty when it has none), or the
    /// location.
    pub content: EventContent,
    /// `chat_id` and `date`, and for a media `file_id`, `media_type` and
    /// whichever of `duration`, `mime_type`, `file_name`, `file_size`
    /// Telegram sent.
    pub metadata: Metadata,
    /// Telegram's message id, as Python's `str()` writes it.
    pub message_id: String,
    /// The account that typed it, as Python's `str()` writes its id:
    /// offered, not imposed.
    pub sender_id: String,
    /// The message's entities (a caption's for a media), the objects among
    /// them; their offsets count UTF-16 code units.
    pub entities: Vec<Map<String, Value>>,
    /// The message this one replies to, or `None`.
    pub reply_to_message_id: Option<String>,
    /// The album this message is a part of, or `None`.
    pub media_group_id: Option<String>,
}

/// An inline-button press, read but not judged: Python's
/// `TelegramCallback`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TelegramCallback {
    /// The callback query's id, which answering it takes.
    pub id: String,
    /// The button's `callback_data`, a claim to check, never a fact.
    pub data: String,
    /// The account that pressed it.
    pub sender_id: String,
    /// The chat of the message the button hangs off, empty when Telegram
    /// sent none.
    pub chat_id: String,
    /// That message's id, or `None`.
    pub message_id: Option<i64>,
    /// That message's text, empty when it has none.
    pub message_text: String,
}

/// One Telegram Update, told apart by the form it took: Python's
/// `TelegramUpdate`. Exactly one of `message` and `callback` is set.
#[derive(Clone, Debug, PartialEq)]
pub struct TelegramUpdate {
    /// The raw `message` object, for a new or an edited message.
    pub message: Option<Map<String, Value>>,
    /// Whether that message is an edit of one already delivered.
    pub edited: bool,
    /// The button press, for a `callback_query` update.
    pub callback: Option<TelegramCallback>,
}

/// Python's truth of a JSON value: no `null`, `false`, zero, empty text,
/// list or object.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

/// Python's `isinstance(value, int) and not isinstance(value, bool)`, the
/// integer.
fn integer(value: &Value) -> Option<i64> {
    value.as_i64()
}

/// The object a member holds, an empty one where it holds anything else:
/// Python's `x if isinstance(x, dict) else {}`.
fn object_or_empty(value: Option<&Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(members)) => members.clone(),
        _ => Map::new(),
    }
}

/// `str(members.get(key, default))`.
fn str_of(members: &Map<String, Value>, key: &str) -> String {
    members.get(key).map_or_else(String::new, python_str)
}

/// The message's entities, Python's `msg.get("entities") or
/// msg.get("caption_entities") or []`, the objects of it where it is a
/// list.
pub(crate) fn entities_of(message: &Map<String, Value>) -> Vec<Map<String, Value>> {
    let raw = [message.get("entities"), message.get("caption_entities")]
        .into_iter()
        .flatten()
        .find(|value| truthy(value));
    let Some(Value::Array(items)) = raw else {
        return Vec::new();
    };
    let objects = items.iter().filter_map(|item| item.as_object().cloned());
    objects.collect()
}

/// Python's `_parse_media(msg)`: the caption and the file's metadata of
/// the first media kind the message holds, or `None` where it holds none or
/// that one has no file to resolve.
fn media_of(message: &Map<String, Value>) -> Option<(EventContent, Metadata)> {
    let kind = MEDIA_FIELDS
        .into_iter()
        .find(|kind| message.contains_key(*kind))?;
    let mut media = message.get(kind)?;
    if kind == "photo" {
        // Telegram sends several sizes; the largest is the last.
        media = media.as_array().and_then(|sizes| sizes.last())?;
    }
    let media = media.as_object()?;
    let file_id = media
        .get("file_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?;
    let caption = match message.get("caption") {
        None => "",
        Some(Value::String(caption)) => caption,
        Some(_) => return None,
    };
    let mut metadata = Metadata::from_iter([
        ("file_id".to_owned(), Value::from(file_id)),
        ("media_type".to_owned(), Value::from(kind)),
    ]);
    for attr in MEDIA_ATTRS {
        if let Some(value) = media.get(attr) {
            metadata.insert(attr.to_owned(), value.clone());
        }
    }
    Some((EventContent::Text(TextContent::new(caption)), metadata))
}

/// Python's location branch: the location, or `None` where it is no
/// object or its coordinates are not numbers (a boolean is none) within
/// their bounds.
fn location_of(location: &Value) -> Option<EventContent> {
    let location = location.as_object()?;
    let latitude = Latitude::new(location.get("latitude")?.as_f64()?).ok()?;
    let longitude = Longitude::new(location.get("longitude")?.as_f64()?).ok()?;
    Some(EventContent::Location(LocationContent::new(
        latitude, longitude,
    )))
}

/// The content of a message, and the metadata a media adds, as Python
/// reads them in its order: a text, a media, a location.
fn content_of(message: &Map<String, Value>) -> Option<(EventContent, Metadata)> {
    match message.get("text") {
        Some(Value::String(text)) => {
            return Some((EventContent::Text(TextContent::new(text)), Metadata::new()));
        }
        Some(_) => return None,
        None => {}
    }
    if let Some(media) = media_of(message) {
        return Some(media);
    }
    let location = location_of(message.get("location")?)?;
    Some((location, Metadata::new()))
}

/// Reads a Telegram `message` into its parts, attributing nothing:
/// Python's `parse_telegram_message(msg)`. Text, media (`photo`, `voice`,
/// `audio`, `video_note`, `video`, `document`) and `location` are read;
/// any other message gives `None`.
#[must_use]
pub fn parse_telegram_message(message: &Value) -> Option<TelegramMessageParts> {
    let message = message.as_object()?;
    let (content, extra) = content_of(message)?;
    let chat = object_or_empty(message.get("chat"));
    let sender = object_or_empty(message.get("from"));
    let reply = object_or_empty(message.get("reply_to_message"));
    let mut metadata = Metadata::from_iter([
        ("chat_id".to_owned(), Value::from(str_of(&chat, "id"))),
        (
            "date".to_owned(),
            message
                .get("date")
                .cloned()
                .unwrap_or_else(|| Value::from(0)),
        ),
    ]);
    metadata.extend(extra);
    let reply_to = reply.get("message_id").filter(|id| !id.is_null());
    let media_group_id = message.get("media_group_id").filter(|id| !id.is_null());
    Some(TelegramMessageParts {
        content,
        metadata,
        message_id: str_of(message, "message_id"),
        sender_id: str_of(&sender, "id"),
        entities: entities_of(message),
        reply_to_message_id: reply_to.map(python_str),
        media_group_id: media_group_id.map(python_str),
    })
}

/// The messages a Telegram Update brings, received on `channel_id`:
/// Python's `parse_telegram_webhook(payload, channel_id)`. Only a
/// `message` is read (an edit, a channel post or a button press gives
/// none); its sender is the account that typed it, its external id and
/// idempotency key `<chat>:<message>`, its raw payload the Update as sent.
/// Check the webhook's secret token
/// ([`TelegramBot`](crate::TelegramBot)'s `verify_signature`) first: the
/// endpoint is public.
#[must_use]
pub fn parse_telegram_webhook(payload: &Metadata, channel_id: &ChannelId) -> Vec<InboundMessage> {
    let Some(message) = payload.get("message").filter(|m| m.is_object()) else {
        return Vec::new();
    };
    let Some(parts) = parse_telegram_message(message) else {
        return Vec::new();
    };
    let chat_id = parts.metadata.get("chat_id").and_then(Value::as_str);
    let chat_id = chat_id.unwrap_or_default().to_owned();
    if chat_id.is_empty() || parts.message_id.is_empty() {
        return Vec::new();
    }
    let external_id = format!("{chat_id}:{}", parts.message_id);
    let mut inbound = InboundMessage::new(channel_id.clone(), parts.sender_id, parts.content);
    inbound.external_id = Some(external_id.clone());
    inbound.provider_message_id = Some(parts.message_id);
    inbound.idempotency_key = Some(external_id);
    inbound.metadata = parts.metadata;
    inbound.raw_payload.clone_from(payload);
    vec![inbound]
}

/// Reads a `callback_query` into its parts: Python's
/// `parse_telegram_callback(cq)`.
#[must_use]
pub fn parse_telegram_callback(query: &Map<String, Value>) -> TelegramCallback {
    let message = object_or_empty(query.get("message"));
    let sender = object_or_empty(query.get("from"));
    let chat = object_or_empty(message.get("chat"));
    let or_empty = |value: Option<&Value>| {
        value
            .filter(|v| truthy(v))
            .map_or_else(String::new, python_str)
    };
    TelegramCallback {
        id: or_empty(query.get("id")),
        data: or_empty(query.get("data")),
        sender_id: or_empty(sender.get("id")),
        chat_id: chat
            .get("id")
            .filter(|id| !id.is_null())
            .map_or_else(String::new, python_str),
        message_id: message.get("message_id").and_then(integer),
        message_text: message
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    }
}

/// Reads an Update and says which form it took: Python's
/// `parse_telegram_update(payload)`. A new `message`, an `edited_message`
/// or a `callback_query`; `None` for any other form.
#[must_use]
pub fn parse_telegram_update(payload: &Value) -> Option<TelegramUpdate> {
    let payload = payload.as_object()?;
    if let Some(Value::Object(message)) = payload.get("message") {
        return Some(TelegramUpdate {
            message: Some(message.clone()),
            edited: false,
            callback: None,
        });
    }
    if let Some(Value::Object(edited)) = payload.get("edited_message") {
        return Some(TelegramUpdate {
            message: Some(edited.clone()),
            edited: true,
            callback: None,
        });
    }
    if let Some(Value::Object(query)) = payload.get("callback_query") {
        return Some(TelegramUpdate {
            message: None,
            edited: false,
            callback: Some(parse_telegram_callback(query)),
        });
    }
    None
}
