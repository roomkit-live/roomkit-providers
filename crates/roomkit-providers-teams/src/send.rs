//! A message sent to a conversation the provider keeps: Python's `send`,
//! botbuilder's `continue_conversation` and `send_activity` as they reach
//! the connector.
//!
//! botbuilder continues the conversation on an activity of its own, with an
//! id it draws, and answers that activity: the message is posted to
//! `v3/conversations/{conversation}/activities/{id}` with that id as its
//! `replyToId`. A message that answers a thread answers the thread's first
//! message instead. The message carries the reference's channel, service
//! URL and conversation, the bot as its sender and the user as its
//! recipient, its text, and `acceptingInput`, in botbuilder's order.

use std::time::Instant;

use roomkit::ChannelError;
use roomkit_core::model::{EventContent, ProviderResult, RoomEvent};
use roomkit_providers_client::Answered;
use roomkit_providers_client::delivery::{
    failed, final_refusal, json_of, python_str, record_send_ms,
};
use serde_json::{Map, Value};

use crate::connector::CallFailed;
use crate::provider::{BotFrameworkTeams, NAME};
use crate::reference::stored_reference;

/// The statuses the connector answers a message it takes with.
const TAKEN: [u16; 3] = [200, 201, 202];

impl BotFrameworkTeams {
    /// Sends `event` to the conversation `to`, whose reference the provider
    /// keeps: Python's `send`. A message that cannot be sent, a refusal and
    /// a connector that cannot be reached among them, is a failed result.
    ///
    /// # Errors
    ///
    /// What reading the store fails with: Python's `RuntimeError` once the
    /// provider is closed.
    pub(crate) async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
    ) -> Result<ProviderResult, ChannelError> {
        let text = text_of(&event.content);
        if text.is_empty() {
            return Ok(final_refusal("empty_message"));
        }
        let Some(kept) = self.conversation_store()?.get(to).await? else {
            // A retry would meet the same unknown conversation: final.
            let mut result = failed("no_conversation_reference");
            result
                .metadata
                .insert("conversation_id".to_owned(), Value::from(to));
            result
                .metadata
                .insert("retryable".to_owned(), Value::Bool(false));
            return Ok(result);
        };
        Ok(self.send_to_reference(&kept, event).await)
    }

    /// Sends `event` to the conversation `reference` refers to, a reference
    /// as the store keeps it: what [`send`](roomkit::providers::teams::TeamsProvider::send)
    /// does once it read the store, for a binding whose store is its host's.
    #[doc(hidden)]
    pub async fn send_to_reference(
        &self,
        reference: &Map<String, Value>,
        event: &RoomEvent,
    ) -> ProviderResult {
        let text = text_of(&event.content);
        // Python's `event.channel_data.thread_id`, when it is not empty.
        let thread = event.channel_data.get("thread_id").and_then(Value::as_str);
        let thread = thread.filter(|thread| !thread.is_empty());
        let started = Instant::now();
        match self.posted(reference, text, thread).await {
            Ok(id) => {
                record_send_ms(NAME, started);
                let mut result = ProviderResult::new(true);
                result.provider_message_id = id;
                result
            }
            Err(CallFailed { words, .. }) => failed(words),
        }
    }

    /// Posts `text` to the conversation `kept` refers to, answering
    /// `thread` or the continuation's activity: the id the connector gave
    /// the message, when it gave one.
    async fn posted(
        &self,
        kept: &Map<String, Value>,
        text: &str,
        thread: Option<&str>,
    ) -> Result<Option<String>, CallFailed> {
        let reference = stored_reference(kept)
            .map_err(|error| CallFailed::of("DeserializationError", error.to_string()))?;
        let replied = thread.map_or_else(|| self.continuation_id(), str::to_owned);
        let conversation = reference
            .get("conversation")
            .and_then(|conversation| conversation.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| CallFailed::of("ValueError", "No value for given attribute"))?;
        let service = reference
            .get("serviceUrl")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let path = format!(
            "v3/conversations/{}/activities/{}",
            quote(conversation),
            quote(&replied)
        );
        let url = connector_url(service, &path)?;
        let activity = outgoing(&reference, text, &replied);
        let answered = self.connector().called(&url, Some(&activity)).await?;
        taken_id(&answered)
    }
}

/// The message botbuilder posts for `text` in the conversation of
/// `reference`, answering `replied`.
fn outgoing(reference: &Map<String, Value>, text: &str, replied: &str) -> Value {
    let mut activity = Map::new();
    activity.insert("type".to_owned(), Value::from("message"));
    let members = [
        ("serviceUrl", "serviceUrl"),
        ("channelId", "channelId"),
        ("from", "bot"),
        ("conversation", "conversation"),
        ("recipient", "user"),
    ];
    for (name, kept) in members {
        if let Some(value) = reference.get(kept) {
            activity.insert(name.to_owned(), value.clone());
        }
    }
    activity.insert("text".to_owned(), Value::from(text));
    activity.insert("inputHint".to_owned(), Value::from("acceptingInput"));
    activity.insert("replyToId".to_owned(), Value::from(replied));
    Value::Object(activity)
}

/// The id the connector's `answered` gives the message, as msrest reads a
/// `ResourceResponse`; its refusal in msrest's words.
fn taken_id(answered: &Answered) -> Result<Option<String>, CallFailed> {
    if !TAKEN.contains(&answered.status) {
        return Err(CallFailed::of(
            "ErrorResponseException",
            refused_words(answered),
        ));
    }
    let id = json_of(&answered.body)
        .and_then(|answer| answer.get("id").cloned())
        .filter(|id| !id.is_null())
        .map(|id| python_str(&id));
    Ok(id.filter(|id| !id.is_empty()))
}

/// What msrest's `ErrorResponseException` says of `answered`: the code and
/// the message of the error the body holds, else the status, else nothing
/// known.
pub(crate) fn refused_words(answered: &Answered) -> String {
    let error = json_of(&answered.body).and_then(|body| body.get("error").cloned());
    if let Some(Value::Object(error)) = error {
        let said = |name: &str| {
            let value = error.get(name).filter(|value| !value.is_null());
            value.map_or_else(|| "None".to_owned(), python_str)
        };
        return format!("({}) {}", said("code"), said("message"));
    }
    if answered.status >= 400 {
        let reason = reqwest::StatusCode::from_u16(answered.status)
            .ok()
            .and_then(|status| status.canonical_reason())
            .unwrap_or_default();
        return format!("Operation returned an invalid status code '{reason}'");
    }
    "Unknown error".to_owned()
}

/// The URL msrest asks for `path` of the connector at `service`: the
/// service URL without its last slashes, then a slash, joined with the
/// path.
pub(crate) fn connector_url(service: &str, path: &str) -> Result<reqwest::Url, CallFailed> {
    let base = format!("{}/", service.trim_end_matches('/'));
    let base = reqwest::Url::parse(&base);
    let base = base.map_err(|error| CallFailed::of("ValueError", error.to_string()))?;
    base.join(path)
        .map_err(|error| CallFailed::of("ValueError", error.to_string()))
}

/// `text` as msrest puts it in a path: Python's `quote(text, safe='')`.
pub(crate) fn quote(text: &str) -> String {
    use std::fmt::Write as _;
    let mut written = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~') {
            written.push(char::from(byte));
        } else {
            // Writing to a `String` does not fail.
            let _infallible = write!(written, "%{byte:02X}");
        }
    }
    written
}

/// The text a content sends, as Python's `extract_event_text` reads it:
/// the body of a text, a rich text, a system message or a template that
/// has one; nothing for any other content.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the content is non-exhaustive: one of no body, now or added later, sends nothing, \
              as Python's reads no body"
)]
fn text_of(content: &EventContent) -> &str {
    match content {
        EventContent::Text(text) => &text.body,
        EventContent::Rich(rich) => &rich.body,
        EventContent::System(system) => &system.body,
        EventContent::Template(template) => template.body.as_deref().unwrap_or_default(),
        _ => "",
    }
}
