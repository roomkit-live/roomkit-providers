//! What the provider keeps of an activity, to send to its conversation
//! later: botbuilder's `ConversationReference`, as Python's
//! `save_conversation_reference` builds it.
//!
//! Python reads the activity into botbuilder's `Activity` with msrest, takes
//! its reference (`TurnContext.get_conversation_reference`) and serializes
//! it. Only the members a reference keeps are read here, as msrest reads
//! them: by their JSON name; a member that is no text written as Python's
//! `str()` of it; `isGroup` a boolean, `1`, `0` or one of the texts `true`,
//! `false`, `1` and `0` in any case; `properties` as it is; a member that
//! is null left out. An account that is no object is refused, as msrest
//! refuses it, and so is a `isGroup` it cannot read.
//!
//! The conversation is kept under its id as the activity writes it, when
//! the id is not empty.

use roomkit::{ChannelError, ClassedError};
use roomkit_providers_client::delivery::python_str;
use serde_json::{Map, Value};

use crate::python::{equal, truthy, type_name};
use crate::store::Reference;

/// The members of an account a reference keeps, in msrest's order.
const ACCOUNT: [&str; 5] = ["id", "name", "aadObjectId", "role", "properties"];

/// The members of a conversation a reference keeps, in msrest's order,
/// `isGroup` read first.
const CONVERSATION: [&str; 7] = [
    "conversationType",
    "id",
    "name",
    "aadObjectId",
    "role",
    "tenantID",
    "properties",
];

/// The channels whose activity id a reference does not keep: Direct Line's
/// and Web Chat's.
const UNREPLIED: [&str; 2] = ["directline", "webchat"];

/// The conversation `activity` is in, and the reference Python keeps of it:
/// none for an activity whose conversation names no id.
///
/// # Errors
///
/// What Python raises: a `DeserializationError` for an account that is no
/// object or a `isGroup` that is no boolean, an `AttributeError` for a
/// conversation that is null, a `TypeError` for an id that is a list or an
/// object.
pub(crate) fn kept_of(
    activity: &Map<String, Value>,
) -> Result<Option<(String, Reference)>, ChannelError> {
    let reference = reference_of(activity)?;
    Ok(conversation_key(activity)?.map(|key| (key, reference)))
}

/// The reference botbuilder takes of `activity`, serialized.
fn reference_of(activity: &Map<String, Value>) -> Result<Reference, ChannelError> {
    let user = account(activity.get("from"))?;
    let conversation = conversation(activity.get("conversation"))?;
    let bot = account(activity.get("recipient"))?;
    let text = |name: &str| {
        activity
            .get(name)
            .filter(|value| !value.is_null())
            .map(python_str)
    };
    let kind = text("type");
    let channel = text("channelId");
    let replied = kind.as_deref() != Some("conversationUpdate")
        && !channel
            .as_deref()
            .is_some_and(|channel| UNREPLIED.contains(&channel));
    let mut reference = Map::new();
    let members = [
        (
            "activityId",
            text("id").filter(|_| replied).map(Value::String),
        ),
        ("user", user.map(Value::Object)),
        ("bot", bot.map(Value::Object)),
        ("conversation", conversation.map(Value::Object)),
        ("channelId", channel.map(Value::String)),
        ("locale", text("locale").map(Value::String)),
        ("serviceUrl", text("serviceUrl").map(Value::String)),
    ];
    for (name, value) in members {
        if let Some(value) = value {
            reference.insert(name.to_owned(), value);
        }
    }
    Ok(reference)
}

/// What botbuilder reads of an activity to ask its roster: its service URL
/// and its conversation's id, as msrest reads them.
pub(crate) struct ReadActivity {
    pub(crate) service_url: Option<String>,
    pub(crate) conversation_id: Option<String>,
}

/// `activity` as botbuilder reads it into its `Activity`: what msrest
/// refuses of the members a turn reads is refused in its words.
///
/// # Errors
///
/// What msrest raises of an account or a conversation that is no object,
/// or of a `isGroup` that is no boolean.
pub(crate) fn read_activity(activity: &Map<String, Value>) -> Result<ReadActivity, ChannelError> {
    let reference = reference_of(activity)?;
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let conversation = reference
        .get("conversation")
        .and_then(|conversation| conversation.get("id"));
    Ok(ReadActivity {
        service_url: text(reference.get("serviceUrl")),
        conversation_id: text(conversation),
    })
}

/// A reference a store gives back, as msrest reads it into botbuilder's
/// `ConversationReference` and writes it again: what a send continues.
///
/// # Errors
///
/// What msrest raises of an account that is no object or a `isGroup` that
/// is no boolean.
pub(crate) fn stored_reference(kept: &Map<String, Value>) -> Result<Reference, ChannelError> {
    let user = account(kept.get("user"))?;
    let bot = account(kept.get("bot"))?;
    let conversation = conversation(kept.get("conversation"))?;
    let text = |name: &str| {
        kept.get(name)
            .filter(|value| !value.is_null())
            .map(python_str)
    };
    let mut reference = Map::new();
    let members = [
        ("activityId", text("activityId").map(Value::String)),
        ("user", user.map(Value::Object)),
        ("bot", bot.map(Value::Object)),
        ("conversation", conversation.map(Value::Object)),
        ("channelId", text("channelId").map(Value::String)),
        ("locale", text("locale").map(Value::String)),
        ("serviceUrl", text("serviceUrl").map(Value::String)),
    ];
    for (name, value) in members {
        if let Some(value) = value {
            reference.insert(name.to_owned(), value);
        }
    }
    Ok(reference)
}

/// An account (`from`, `recipient`) as msrest reads and writes it.
fn account(value: Option<&Value>) -> Result<Option<Map<String, Value>>, ChannelError> {
    let Some(members) = object_of(value)? else {
        return Ok(None);
    };
    Ok(Some(kept_members(members, &ACCOUNT, Map::new())))
}

/// A conversation as msrest reads and writes it: `isGroup` first.
fn conversation(value: Option<&Value>) -> Result<Option<Map<String, Value>>, ChannelError> {
    let Some(members) = object_of(value)? else {
        return Ok(None);
    };
    let mut kept = Map::new();
    if let Some(flag) = members.get("isGroup").filter(|flag| !flag.is_null()) {
        kept.insert("isGroup".to_owned(), Value::Bool(boolean(flag)?));
    }
    Ok(Some(kept_members(members, &CONVERSATION, kept)))
}

/// `kept` with each of `names` that `members` holds, not null: a text as
/// Python's `str()` of it, `properties` as it is.
fn kept_members(
    members: &Map<String, Value>,
    names: &[&str],
    mut kept: Map<String, Value>,
) -> Map<String, Value> {
    for name in names {
        let Some(value) = members.get(*name).filter(|value| !value.is_null()) else {
            continue;
        };
        let value = if *name == "properties" {
            value.clone()
        } else {
            Value::String(python_str(value))
        };
        kept.insert((*name).to_owned(), value);
    }
    kept
}

/// The object `value` is, none for null or absent: msrest's reading of a
/// model.
fn object_of(value: Option<&Value>) -> Result<Option<&Map<String, Value>>, ChannelError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(members)) => Ok(Some(members)),
        Some(other) => Err(raised(
            "DeserializationError",
            format!(
                "Unable to deserialize to object: type, AttributeError: '{}' object has no attribute 'get'",
                type_name(other)
            ),
        )),
    }
}

/// `value` as msrest reads a boolean.
fn boolean(value: &Value) -> Result<bool, ChannelError> {
    for flag in [true, false] {
        let number = Value::from(u8::from(flag));
        if equal(value, &Value::Bool(flag)) || equal(value, &number) {
            return Ok(flag);
        }
    }
    if let Value::String(text) = value {
        match text.to_lowercase().as_str() {
            "true" | "1" => return Ok(true),
            "false" | "0" => return Ok(false),
            _ => {}
        }
    }
    let written = python_str(value);
    Err(raised(
        "DeserializationError",
        format!(
            "Unable to deserialize response data. Data: {written}, bool, TypeError: Invalid boolean value: {written}"
        ),
    ))
}

/// The key Python keeps the conversation under:
/// `activity_dict.get("conversation", {}).get("id", "")`, when it is
/// truthy, as JSON writes a key of a Python dict.
fn conversation_key(activity: &Map<String, Value>) -> Result<Option<String>, ChannelError> {
    let id = match activity.get("conversation") {
        None => return Ok(None),
        Some(Value::Object(conversation)) => conversation.get("id"),
        Some(other) => {
            let class = if other.is_null() {
                "NoneType"
            } else {
                type_name(other)
            };
            return Err(raised(
                "AttributeError",
                format!("'{class}' object has no attribute 'get'"),
            ));
        }
    };
    let Some(id) = id.filter(|id| truthy(id)) else {
        return Ok(None);
    };
    match id {
        Value::Bool(_) => Ok(Some(id.to_string())),
        Value::Array(_) | Value::Object(_) => Err(raised(
            "TypeError",
            format!("unhashable type: '{}'", type_name(id)),
        )),
        Value::Null | Value::Number(_) | Value::String(_) => Ok(Some(python_str(id))),
    }
}

/// What Python raises: an instance of `class` saying `words`.
pub(crate) fn raised(class: &str, words: String) -> ChannelError {
    Box::new(ClassedError::new(class, Words(words)))
}

/// An error that says its words.
#[derive(Debug)]
pub(crate) struct Words(pub(crate) String);

impl std::fmt::Display for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Words {}

#[cfg(test)]
mod tests {
    use super::*;

    const CASES: &str = include_str!("../tests/fixtures/python_teams_cases.json");

    /// What Python kept or raised, and what the port keeps or raises, for
    /// each case of `save_conversation_reference`.
    #[test]
    fn every_conversation_is_kept_as_python_keeps_it() {
        let fixture: Value = serde_json::from_str(CASES).unwrap();
        let mut replayed = 0;
        for case in fixture["cases"].as_array().unwrap() {
            if case["call"] != "teams_save_conversation_reference" {
                continue;
            }
            let received = case["request"]["received"].as_object().unwrap();
            let expected = &case["expected"];
            let kept = match kept_of(received) {
                Ok(None) => serde_json::json!({"stored": {}}),
                Ok(Some((key, reference))) => serde_json::json!({"stored": {key: reference}}),
                Err(error) => {
                    let classed = error.downcast_ref::<ClassedError>().unwrap();
                    serde_json::json!({"error": [classed.class(), classed.error().to_string()]})
                }
            };
            let python = match expected.get("error") {
                Some(error) => serde_json::json!({"error": [error["class"], error["message"]]}),
                None => serde_json::json!({"stored": expected["stored"]}),
            };
            assert_eq!(kept, python, "{}", case["name"]);
            replayed += 1;
        }
        assert_eq!(replayed, 22);
    }
}
