//! What a Buzz relay's events are read as: Python's `parse_buzz_event`,
//! `default_message_parser`, `parse_buzz_reaction` and
//! `huddle_announcement_parser`, each taking an event as the relay writes
//! it, a JSON object, as Python's take a dict.

use std::fmt;
use std::sync::Arc;

use roomkit_core::model::{ChannelId, InboundMessage, Metadata, TextContent};
use roomkit_providers_client::delivery::python_str;
use serde::Serialize;
use serde_json::Value;

use crate::json::{int_of, is_kind, member, python_strip, tags_of, text_of, truthy};

/// The kind of a Buzz channel's chat message.
pub const KIND_STREAM_MESSAGE: u16 = 9;

/// The kind of a reaction (NIP-25): its content the emoji, its last `e` tag
/// the event reacted to.
pub const KIND_REACTION: u16 = 7;

/// The kind of a deletion (NIP-09), with which Buzz retracts a reaction.
pub const KIND_DELETION: u16 = 5;

/// The kind of a huddle's announcement: a huddle just started in the
/// channel.
pub const KIND_HUDDLE_STARTED: u16 = 48100;

/// Why a reader could not read an event: what Python's raised, in Rust's
/// words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuzzReadError(String);

impl BuzzReadError {
    pub(crate) fn new(said: impl Into<String>) -> Self {
        Self(said.into())
    }
}

impl fmt::Display for BuzzReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BuzzReadError {}

/// A reader of the relay's events into messages: Python's
/// `BuzzMessageParser`, handed an event and the agent's own public key in
/// hex. `Ok(None)` skips the event; an error is the source's, which
/// connects again, as Python's raising parser.
pub type BuzzParser = Arc<
    dyn Fn(&Value, Option<&str>) -> Result<Option<InboundMessage>, BuzzReadError> + Send + Sync,
>;

/// Reads `event`, a channel's chat message, as a message on the channel
/// `channel_id`: Python's `parse_buzz_event`. `None` for the agent's own,
/// where `ignore_own` and its key `own_pubkey` is known, and for one whose
/// content is empty.
///
/// The message's thread is the NIP-10 root its `e` tags mark, else the
/// event it replies to. Its metadata holds the Nostr id, kind and creation
/// time (`nostr_event_id`, `nostr_kind`, `nostr_created_at`), the channel
/// its `h` tag names (`buzz_channel_id`, `""` for none) and, for a reply,
/// the event it answers (`nostr_reply_to`).
///
/// ```
/// use roomkit_core::model::ChannelId;
/// use roomkit_providers_buzz::parse_buzz_event;
/// use serde_json::json;
///
/// let event = json!({"id": "ab", "pubkey": "cd", "kind": 9, "created_at": 1,
///                    "tags": [["h", "room"]], "content": "hello"});
/// let channel = ChannelId::new("buzz").unwrap();
/// let message = parse_buzz_event(&event, &channel, Some("ef"), true).unwrap().unwrap();
/// assert_eq!(message.sender_id, "cd");
/// assert!(parse_buzz_event(&event, &channel, Some("cd"), true).unwrap().is_none());
/// ```
///
/// # Errors
///
/// A content that is no text, and a creation time that is no number, which
/// Python's raises on (a relay source never hands either: such an event
/// does not verify).
pub fn parse_buzz_event(
    event: &Value,
    channel_id: &ChannelId,
    own_pubkey: Option<&str>,
    ignore_own: bool,
) -> Result<Option<InboundMessage>, BuzzReadError> {
    let pubkey = text_of(event, "pubkey");
    if ignore_own && own_pubkey.is_some_and(|own| !own.is_empty() && pubkey == own) {
        return Ok(None);
    }
    let Some(content) = member(event, "content").filter(|content| truthy(content)) else {
        return Ok(None);
    };
    let event_id = text_of(event, "id");
    // Python reads the creation time before it makes the message's text.
    let created_at = int_of(event, "created_at").map_err(BuzzReadError::new)?;
    let Value::String(text) = content else {
        return Err(BuzzReadError::new(format!(
            "the content of a message is no text: {content}"
        )));
    };
    let (metadata, thread) = metadata_of(event, &event_id, created_at);
    let mut message = InboundMessage::new(channel_id.clone(), pubkey, TextContent::new(text));
    message.external_id = Some(event_id.clone());
    message.idempotency_key = key_of(event_id);
    message.thread_id = thread.as_ref().map(python_str);
    message.metadata = metadata;
    Ok(Some(message))
}

/// The metadata of a chat message, Python's, and the root of its thread:
/// the event's id, kind and time, its Buzz channel (its `h` tag), and the
/// event it answers, NIP-10's, where it marks one.
fn metadata_of(event: &Value, event_id: &str, created_at: i64) -> (Metadata, Option<Value>) {
    let tags = tags_of(event);
    let tagged = |name: &str, length: usize, marker: Option<&str>| {
        let marked = |tag: &crate::json::Tag<'_>| {
            marker.is_none_or(|marker| tag.at(3).as_ref().and_then(Value::as_str) == Some(marker))
        };
        let found = tags
            .iter()
            .find(|tag| tag.len() >= length && tag.named(name) && marked(tag));
        found.and_then(|tag| tag.at(1))
    };
    let mut metadata = Metadata::new();
    metadata.insert("nostr_event_id".to_owned(), Value::from(event_id));
    let kind = member(event, "kind").cloned().unwrap_or(Value::Null);
    metadata.insert("nostr_kind".to_owned(), kind);
    metadata.insert("nostr_created_at".to_owned(), Value::from(created_at));
    let channel = tagged("h", 2, None).unwrap_or_else(|| Value::from(""));
    metadata.insert("buzz_channel_id".to_owned(), channel);
    let root = tagged("e", 4, Some("root")).filter(truthy);
    let reply = tagged("e", 4, Some("reply")).filter(truthy);
    let thread = root.or_else(|| reply.clone());
    if let Some(reply) = reply {
        metadata.insert("nostr_reply_to".to_owned(), reply);
    }
    (metadata, thread)
}

/// The reader of a channel's chat messages on the channel `channel_id`, as
/// `ignore_own` says: Python's `default_message_parser`, which a relay
/// source reads with unless it is handed another.
#[must_use]
pub fn default_message_parser(channel_id: ChannelId, ignore_own: bool) -> BuzzParser {
    Arc::new(move |event, own_pubkey| parse_buzz_event(event, &channel_id, own_pubkey, ignore_own))
}

/// Whether a reaction was added or retracted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReactionAction {
    /// A reaction (kind 7).
    Add,
    /// A deletion (kind 5), with which Buzz retracts a reaction.
    Remove,
}

/// A reaction added or retracted: the dict Python's `parse_buzz_reaction`
/// gives and its source hands `on_event`, the same members. A retraction
/// names neither its emoji nor the event it reacted to, which the wire
/// does not say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BuzzReaction {
    /// Added or retracted.
    pub action: ReactionAction,
    /// The emoji added; `None` for a retraction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// Who reacted: the author's public key.
    pub user_id: String,
    /// The event reacted to; `None` for a retraction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_event_id: Option<String>,
    /// The reaction's event: the one retracted, for a retraction.
    pub reaction_event_id: String,
    /// The relay channel the source read it on; `None` from the reader
    /// alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

/// Reads `event` as a reaction added (kind 7) or retracted (kind 5):
/// Python's `parse_buzz_reaction`. A reaction's target is its last `e`
/// tag, as NIP-25 and Block's relay read it; a retraction's, its first.
/// `None` for any other kind, and for an event that names no target.
///
/// ```
/// use roomkit_providers_buzz::{ReactionAction, parse_buzz_reaction};
/// use serde_json::json;
///
/// let event = json!({"id": "r1", "pubkey": "cd", "kind": 7, "content": "+",
///                    "tags": [["e", "first"], ["e", "target"]]});
/// let reaction = parse_buzz_reaction(&event).unwrap();
/// assert_eq!(reaction.action, ReactionAction::Add);
/// assert_eq!(reaction.target_event_id.as_deref(), Some("target"));
/// ```
#[must_use]
pub fn parse_buzz_reaction(event: &Value) -> Option<BuzzReaction> {
    let tags = tags_of(event);
    let targets: Vec<Value> = tags
        .iter()
        .filter(|tag| tag.len() >= 2 && tag.named("e"))
        .filter_map(|tag| tag.at(1))
        .collect();
    let user_id = text_of(event, "pubkey");
    if is_kind(event, KIND_REACTION) {
        let target = targets.last().filter(|target| truthy(target))?;
        let emoji = member(event, "content").filter(|content| truthy(content));
        return Some(BuzzReaction {
            action: ReactionAction::Add,
            emoji: Some(emoji.map(python_str).unwrap_or_default()),
            user_id,
            target_event_id: Some(python_str(target)),
            reaction_event_id: text_of(event, "id"),
            channel_id: None,
        });
    }
    if !is_kind(event, KIND_DELETION) {
        return None;
    }
    let target = targets.first().filter(|target| truthy(target))?;
    Some(BuzzReaction {
        action: ReactionAction::Remove,
        emoji: None,
        user_id,
        target_event_id: None,
        reaction_event_id: python_str(target),
        channel_id: None,
    })
}

/// The idempotency key of an event of id `event_id`: none for a blank id,
/// which names no message, as Python's model reads a blank key.
fn key_of(event_id: String) -> Option<String> {
    (!python_strip(&event_id).is_empty()).then_some(event_id)
}

/// The reader of huddle announcements (kind 48100) on the channel
/// `channel_id`: Python's `huddle_announcement_parser`. Each is a message
/// `huddle started: <id>` whose metadata holds the huddle's ephemeral
/// channel (`ephemeral_channel_id`). An announcement made before
/// `started_after` (in seconds since 1970), which the relay replays from
/// its history, is skipped, and so is one whose content names no huddle.
/// The agent's own announcements are read too, as Python's.
#[must_use]
pub fn huddle_announcement_parser(channel_id: ChannelId, started_after: Option<i64>) -> BuzzParser {
    Arc::new(move |event, _own_pubkey| {
        if !is_kind(event, KIND_HUDDLE_STARTED) {
            return Ok(None);
        }
        if let Some(started_after) = started_after
            && int_of(event, "created_at").map_err(BuzzReadError::new)? < started_after
        {
            return Ok(None);
        }
        let Some(huddle) = huddle_of(event) else {
            return Ok(None);
        };
        let huddle = python_str(&huddle);
        let event_id = text_of(event, "id");
        let body = TextContent::new(format!("huddle started: {huddle}"));
        let mut message = InboundMessage::new(channel_id.clone(), text_of(event, "pubkey"), body);
        message.external_id = Some(event_id.clone());
        message.idempotency_key = key_of(event_id);
        let mut metadata = Metadata::new();
        metadata.insert("ephemeral_channel_id".to_owned(), Value::from(huddle));
        message.metadata = metadata;
        Ok(Some(message))
    })
}

/// The huddle an announcement names: the `ephemeral_channel_id` of the JSON
/// object its content writes, `{}` where it has none. `None` where its
/// content is no text, writes no JSON, or no object that names one, as
/// Python's catches each.
fn huddle_of(event: &Value) -> Option<Value> {
    let content = member(event, "content").filter(|content| truthy(content));
    let content = match content {
        None => "{}",
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return None,
    };
    let read: Value = serde_json::from_str(content).ok()?;
    read.as_object()?.get("ephemeral_channel_id").cloned()
}

#[cfg(test)]
mod tests {
    use roomkit_core::model::ChannelId;
    use serde_json::json;

    use super::{huddle_announcement_parser, parse_buzz_event, parse_buzz_reaction};

    fn channel() -> ChannelId {
        ChannelId::new("buzz").unwrap()
    }

    // A thread's root is the event its `root` tag marks, else the one it
    // replies to; only a reply names what it answers.
    #[test]
    fn a_reply_is_threaded_on_its_root() {
        let event = json!({"id": "m", "pubkey": "p", "content": "hi", "tags": [
            ["e", "parent", "", "reply"], ["e", "root", "", "root"]]});
        let message = parse_buzz_event(&event, &channel(), None, true)
            .unwrap()
            .unwrap();
        assert_eq!(message.thread_id.as_deref(), Some("root"));
        assert_eq!(message.metadata["nostr_reply_to"], json!("parent"));
    }

    #[test]
    fn a_retraction_names_its_first_e_tag() {
        let event =
            json!({"id": "d", "pubkey": "p", "kind": 5, "tags": [["e", "r1"], ["e", "r2"]]});
        let reaction = parse_buzz_reaction(&event).unwrap();
        assert_eq!(reaction.reaction_event_id, "r1");
        assert_eq!(serde_json::to_value(&reaction).unwrap().get("emoji"), None);
    }

    #[test]
    fn an_announcement_names_its_huddle() {
        let parser = huddle_announcement_parser(channel(), Some(10));
        let event = |created_at, content| {
            json!({"id": "a", "pubkey": "p", "kind": 48100, "created_at": created_at,
                   "content": content})
        };
        let read = parser(&event(10, "{\"ephemeral_channel_id\": 7}"), None)
            .unwrap()
            .unwrap();
        assert_eq!(read.metadata["ephemeral_channel_id"], json!("7"));
        assert!(
            parser(&event(9, "{\"ephemeral_channel_id\": 7}"), None)
                .unwrap()
                .is_none()
        );
        assert!(parser(&event(10, "[1]"), None).unwrap().is_none());
    }
}
