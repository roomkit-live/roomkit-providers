//! What a Bot Framework activity brings, read as Python's Teams readers
//! read it: `parse_teams_webhook`, `parse_teams_activity`, `is_bot_added`
//! and `parse_teams_reactions`.
//!
//! Python's readers take an absent member as its default and a member of
//! any type as it is; where they call a method a member's type does not
//! have (`.get` on a text, `.strip` on a number), they raise, and these
//! fail, in Python's words.

use std::sync::LazyLock;

use roomkit::RoomKitError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, TextContent};
use serde_json::{Map, Value};

use crate::python::{equal, is_space, strip, truthy, type_name};

/// The default of a member Python reads with `.get(key, {})`.
static EMPTY_OBJECT: LazyLock<Value> = LazyLock::new(|| Value::Object(Map::new()));
/// The default of a member Python reads with `.get(key, [])`.
static EMPTY_LIST: LazyLock<Value> = LazyLock::new(|| Value::Array(Vec::new()));

/// The messages a Bot Framework activity brings, received on
/// `channel_id`: Python's `parse_teams_webhook(payload, channel_id)`.
///
/// A `message` activity with a text gives one message, its text stripped;
/// in a group chat or a channel, the `<at>…</at>` mentions are cut from it,
/// and a text left empty gives none. The message is from `from.id`, its
/// external id, provider's id and idempotency key the activity's `id` (a
/// blank one names no idempotency key), its thread `replyToId`; its
/// metadata the sender's name, the conversation's id and type, whether it
/// is a group, whether the bot is mentioned (always in a personal chat),
/// the service URL, the tenant and `replyToId`; its raw payload the
/// activity itself.
///
/// Check the request's token first (the provider's `verify_signature`, on
/// the body this payload was read from): the endpoint is public, and a
/// forged activity reads as well as Microsoft's.
///
/// # Errors
///
/// What Python's reader raises: a member of a type it calls a missing
/// method on (a text that is no text, a conversation, sender, recipient,
/// entity or `channelData` that is no object, entities that are no list);
/// a sender's id, an activity's id or a thread that is no text, which
/// Python's `InboundMessage` refuses.
pub fn parse_teams_webhook(
    payload: &Metadata,
    channel_id: &ChannelId,
) -> Result<Vec<InboundMessage>, RoomKitError> {
    if !is_type(payload, "message") {
        return Ok(Vec::new());
    }
    let text = match payload.get("text") {
        None => "",
        Some(Value::String(text)) => text,
        Some(other) => return Err(no_attribute(other, "strip")),
    };
    let mut text = strip(text).to_owned();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let conversation = object(member_or(payload, "conversation", &EMPTY_OBJECT))?;
    let is_group = is_group(conversation);
    if truthy(&is_group) {
        let cut = without_mentions(&text);
        strip(&cut).clone_into(&mut text);
        if text.is_empty() {
            return Ok(Vec::new());
        }
    }
    let sender = object(member_or(payload, "from", &EMPTY_OBJECT))?;
    let sender_id = text_or(sender, "id", "");
    let conversation_id = text_or(conversation, "id", "");
    let bot_id = text_or(
        object(member_or(payload, "recipient", &EMPTY_OBJECT))?,
        "id",
        "",
    );
    let mentioned = truthy(&bot_id) && mentions(payload, &bot_id)?;
    // In a personal chat the bot is always addressed.
    let bot_mentioned = mentioned || !truthy(&is_group);
    let reply_to_id = payload.get("replyToId").filter(|id| truthy(id)).cloned();
    let metadata = Metadata::from_iter([
        ("sender_name".to_owned(), text_or(sender, "name", "")),
        ("conversation_id".to_owned(), conversation_id),
        (
            "conversation_type".to_owned(),
            text_or(conversation, "conversationType", "personal"),
        ),
        ("is_group".to_owned(), is_group),
        ("bot_mentioned".to_owned(), Value::Bool(bot_mentioned)),
        ("service_url".to_owned(), text_or(payload, "serviceUrl", "")),
        ("tenant_id".to_owned(), tenant_of(payload)?),
        (
            "reply_to_id".to_owned(),
            reply_to_id.clone().unwrap_or_else(|| Value::from("")),
        ),
    ]);
    let sender_id = required_text(&sender_id, "sender_id")?;
    let id = optional_text(payload.get("id"), "external_id")?;
    let thread_id = optional_text(reply_to_id.as_ref(), "thread_id")?;
    let mut inbound = InboundMessage::new(channel_id.clone(), sender_id, TextContent::new(text));
    // A blank id names no message: Python's model reads a blank idempotency
    // key as none (RFC §13.4), its id fields as written.
    inbound.idempotency_key = id.clone().filter(|id| !strip(id).is_empty());
    inbound.external_id.clone_from(&id);
    inbound.provider_message_id = id;
    inbound.thread_id = thread_id;
    inbound.metadata = metadata;
    inbound.raw_payload.clone_from(payload);
    Ok(vec![inbound])
}

/// The common fields of an activity: Python's
/// `parse_teams_activity(payload)`. Its members `activity_type`,
/// `conversation_id`, `conversation_type` (`"personal"` by default),
/// `conversation_name`, `is_group`, `service_url`, `tenant_id`,
/// `sender_id`, `sender_name`, `bot_id` and `reply_to_id` hold what the
/// activity writes, an empty text where it writes nothing;
/// `members_added` and `members_removed` the ids of its members, each an
/// empty text where a member has none.
///
/// # Errors
///
/// What Python's reader raises: a conversation, sender, recipient, member
/// or `channelData` that is no object; members that are no list.
pub fn parse_teams_activity(payload: &Metadata) -> Result<Metadata, RoomKitError> {
    let conversation = object(member_or(payload, "conversation", &EMPTY_OBJECT))?;
    let is_group = is_group(conversation);
    let sender = member_or(payload, "from", &EMPTY_OBJECT);
    let recipient = member_or(payload, "recipient", &EMPTY_OBJECT);
    Ok(Metadata::from_iter([
        ("activity_type".to_owned(), text_or(payload, "type", "")),
        (
            "conversation_id".to_owned(),
            text_or(conversation, "id", ""),
        ),
        (
            "conversation_type".to_owned(),
            text_or(conversation, "conversationType", "personal"),
        ),
        (
            "conversation_name".to_owned(),
            text_or(conversation, "name", ""),
        ),
        ("is_group".to_owned(), is_group),
        ("service_url".to_owned(), text_or(payload, "serviceUrl", "")),
        ("tenant_id".to_owned(), tenant_of(payload)?),
        ("sender_id".to_owned(), text_or(object(sender)?, "id", "")),
        (
            "sender_name".to_owned(),
            text_or(object(sender)?, "name", ""),
        ),
        ("bot_id".to_owned(), text_or(object(recipient)?, "id", "")),
        ("reply_to_id".to_owned(), text_or(payload, "replyToId", "")),
        (
            "members_added".to_owned(),
            member_ids(payload, "membersAdded")?,
        ),
        (
            "members_removed".to_owned(),
            member_ids(payload, "membersRemoved")?,
        ),
    ]))
}

/// Whether a `conversationUpdate` activity adds the bot: Python's
/// `is_bot_added(payload, bot_id)`. The bot is `bot_id`, or, where it is
/// `None` or empty, the activity's `recipient.id`; with neither, it is not
/// added.
///
/// # Errors
///
/// What Python's function raises: a recipient or a member that is no
/// object, members that are no list.
pub fn is_bot_added(payload: &Metadata, bot_id: Option<&str>) -> Result<bool, RoomKitError> {
    if !is_type(payload, "conversationUpdate") {
        return Ok(false);
    }
    let bot = match bot_id {
        Some(bot_id) if !bot_id.is_empty() => Value::from(bot_id),
        _ => text_or(
            object(member_or(payload, "recipient", &EMPTY_OBJECT))?,
            "id",
            "",
        ),
    };
    if !truthy(&bot) {
        return Ok(false);
    }
    for member in items(member_or(payload, "membersAdded", &EMPTY_LIST))? {
        if object(member)?.get("id").is_some_and(|id| equal(id, &bot)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The reactions a `messageReaction` activity brings: Python's
/// `parse_teams_reactions(payload)`. Each holds `action` (`"add"` for one
/// of `reactionsAdded`, `"remove"` for one of `reactionsRemoved`), `emoji`
/// (the reaction's `type`), `sender_id`, `sender_name` and
/// `target_activity_id` (the activity's `replyToId`), an empty text for
/// what the activity does not write; the added ones first.
///
/// # Errors
///
/// What Python's function raises: a sender or a reaction that is no
/// object, reactions that are no list.
pub fn parse_teams_reactions(payload: &Metadata) -> Result<Vec<Metadata>, RoomKitError> {
    if !is_type(payload, "messageReaction") {
        return Ok(Vec::new());
    }
    let sender = object(member_or(payload, "from", &EMPTY_OBJECT))?;
    let sender_id = text_or(sender, "id", "");
    let sender_name = text_or(sender, "name", "");
    let target = text_or(payload, "replyToId", "");
    let mut reactions = Vec::new();
    for (action, member) in [("add", "reactionsAdded"), ("remove", "reactionsRemoved")] {
        for reaction in items(member_or(payload, member, &EMPTY_LIST))? {
            reactions.push(Metadata::from_iter([
                ("action".to_owned(), Value::from(action)),
                ("emoji".to_owned(), text_or(object(reaction)?, "type", "")),
                ("sender_id".to_owned(), sender_id.clone()),
                ("sender_name".to_owned(), sender_name.clone()),
                ("target_activity_id".to_owned(), target.clone()),
            ]));
        }
    }
    Ok(reactions)
}

/// Whether the activity's `type` is `kind`.
fn is_type(payload: &Metadata, kind: &str) -> bool {
    payload.get("type").is_some_and(|written| written == kind)
}

/// Python's `conversation.get("isGroup", False) or
/// conversation.get("conversationType") in ("groupChat", "channel")`: the
/// flag itself where it is true, else whether the type is a group's.
fn is_group(conversation: &Map<String, Value>) -> Value {
    let flag = conversation
        .get("isGroup")
        .cloned()
        .unwrap_or(Value::Bool(false));
    if truthy(&flag) {
        return flag;
    }
    let kind = conversation.get("conversationType");
    let group = ["groupChat", "channel"]
        .iter()
        .any(|named| kind.is_some_and(|kind| equal(kind, &Value::from(*named))));
    Value::Bool(group)
}

/// `text` with every match of Python's `<at>[^<]*</at>\s*` cut out.
fn without_mentions(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, inside)) = rest.split_once("<at>") {
        kept.push_str(before);
        // `[^<]*` takes the name up to the first `<`, which must open `</at>`.
        let closed = inside
            .split_once('<')
            .and_then(|(_, after)| after.strip_prefix("/at>"));
        if let Some(after) = closed {
            rest = after.trim_start_matches(is_space);
        } else {
            // No match from this `<`: the next try starts one character on.
            kept.push('<');
            rest = rest.get(before.len() + 1..).unwrap_or_default();
        }
    }
    kept.push_str(rest);
    kept
}

/// Whether one of the activity's entities is a mention of `bot_id`, the
/// first one that is ending the search, as Python's `any` ends it.
fn mentions(payload: &Metadata, bot_id: &Value) -> Result<bool, RoomKitError> {
    for entity in items(member_or(payload, "entities", &EMPTY_LIST))? {
        let entity = object(entity)?;
        if !entity.get("type").is_some_and(|kind| kind == "mention") {
            continue;
        }
        let mentioned = object(member_or(entity, "mentioned", &EMPTY_OBJECT))?;
        if mentioned.get("id").is_some_and(|id| equal(id, bot_id)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Python's `payload.get("channelData", {}).get("tenant", {}).get("id", "")`.
fn tenant_of(payload: &Metadata) -> Result<Value, RoomKitError> {
    let channel_data = object(member_or(payload, "channelData", &EMPTY_OBJECT))?;
    let tenant = object(member_or(channel_data, "tenant", &EMPTY_OBJECT))?;
    Ok(text_or(tenant, "id", ""))
}

/// The `id` of each member the activity lists under `key`, an empty text
/// for a member with none.
fn member_ids(payload: &Metadata, key: &str) -> Result<Value, RoomKitError> {
    let members = items(member_or(payload, key, &EMPTY_LIST))?;
    let ids = members
        .iter()
        .map(|member| Ok(text_or(object(member)?, "id", "")))
        .collect::<Result<Vec<_>, RoomKitError>>()?;
    Ok(Value::Array(ids))
}

/// The member `key` of `fields`, or `default` where it is absent: Python's
/// `.get(key, default)`.
fn member_or<'a>(fields: &'a Map<String, Value>, key: &str, default: &'a Value) -> &'a Value {
    fields.get(key).unwrap_or(default)
}

/// The member `key` of `fields` as written, or the text `default` where it
/// is absent.
fn text_or(fields: &Map<String, Value>, key: &str, default: &str) -> Value {
    fields
        .get(key)
        .cloned()
        .unwrap_or_else(|| Value::from(default))
}

/// The object `value` is, on which Python calls `.get`; Python's
/// `AttributeError` for any other value.
fn object(value: &Value) -> Result<&Map<String, Value>, RoomKitError> {
    match value {
        Value::Object(members) => Ok(members),
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_)) => Err(no_attribute(other, "get")),
    }
}

/// The items Python's `for item in value` takes of a value each item of
/// which it then calls `.get` on: a list's items; nothing of an empty text
/// or object; for any other text or object, whose items are texts, the
/// `AttributeError` of the first; for a value Python cannot iterate, its
/// `TypeError`.
fn items(value: &Value) -> Result<&[Value], RoomKitError> {
    match value {
        Value::Array(items) => Ok(items),
        Value::String(text) if text.is_empty() => Ok(&[]),
        Value::Object(members) if members.is_empty() => Ok(&[]),
        Value::String(_) | Value::Object(_) => Err(no_attribute(&Value::from(""), "get")),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => Err(RoomKitError::Type(
            format!("'{}' object is not iterable", type_name(other)),
        )),
    }
}

/// The text Python's `InboundMessage` requires of its member `field`.
fn required_text(value: &Value, field: &str) -> Result<String, RoomKitError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            Err(not_text(field))
        }
    }
}

/// The text, or none, Python's `InboundMessage` takes of its member `field`.
fn optional_text(value: Option<&Value>, field: &str) -> Result<Option<String>, RoomKitError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
            Err(not_text(field))
        }
    }
}

/// Python's `AttributeError` for a call of `attribute` on `value`.
fn no_attribute(value: &Value, attribute: &str) -> RoomKitError {
    RoomKitError::Value(format!(
        "'{}' object has no attribute '{attribute}'",
        type_name(value)
    ))
}

/// Pydantic's refusal of a member that must be a text.
fn not_text(field: &str) -> RoomKitError {
    RoomKitError::Value(format!(
        "1 validation error for InboundMessage\n{field}\n  Input should be a valid string"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_cut_as_python_s_pattern_cuts_them() {
        assert_eq!(without_mentions("<at>Bot</at>  hi"), "hi");
        assert_eq!(
            without_mentions("a <at>B</at> b <at>C</at>\u{1c}c"),
            "a b c"
        );
        assert_eq!(
            without_mentions("<at>Room<b>Bot</b></at> hi"),
            "<at>Room<b>Bot</b></at> hi"
        );
        assert_eq!(without_mentions("<<at>x</at>y"), "<y");
        assert_eq!(without_mentions("<at>unclosed"), "<at>unclosed");
    }
}
