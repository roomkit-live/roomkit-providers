//! The split MMS of VoiceMeUp, joined as Python's `VoiceMeUpSMSProvider`
//! joins it: its `parse_inbound`, its `configure_mms` and its timer.
//!
//! VoiceMeUp posts a picture sent with a text as two webhooks: first the
//! text, with a wrapper for an attachment (an HTML page of the MMS, not the
//! picture), then the picture. The provider keeps the first, by its
//! sender, its recipient and its time of transmission, and gives the
//! second with the first's text and both hashes. A first part whose
//! picture does not come in time is handed, as a text alone, to the
//! callback `configure_mms` names, or dropped with a warning where it names
//! none.
//!
//! The parts are kept per provider (its clones share them), as Python keeps
//! them per instance. The timer of a first part runs on the Tokio runtime
//! `parse_inbound` is called on; called outside any, as Python's is with no
//! event loop running, it starts none, and the first part waits for its
//! picture however long it takes.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use roomkit::RoomKitError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_client::delivery::python_str;
use serde_json::Value;

use crate::provider::truthy;
use crate::webhook::{TYPE_FIELDS, URL_FIELDS, either, inbound_message, no_text};

/// Where the provider's logs go.
const TARGET: &str = "roomkit::providers::voicemeup";

/// How long a first part waits for its picture unless configured:
/// Python's `timeout_seconds=5.0`.
const TIMEOUT_SECONDS: f64 = 5.0;

/// Every field of a picture, which a first part handed alone leaves out.
const ATTACHMENT_FIELDS: [&str; 4] = [
    "attachment",
    "attachment_url",
    "attachment_mime_type",
    "attachment_type",
];

/// What a first part whose picture did not come in time is handed to: the
/// message of its text alone. Python's `on_timeout` takes a function or a
/// coroutine function; a function of Rust's answers a future, ready at once
/// for one that does its work before it answers.
pub type OnMmsTimeout =
    Arc<dyn Fn(InboundMessage) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// How the provider joins a split MMS: Python's `configure_mms(*,
/// timeout_seconds=5.0, on_timeout=None)`.
#[derive(Clone)]
pub struct ConfigureMmsOptions {
    /// How long a first part waits for its picture, in seconds; none below
    /// zero.
    pub timeout_seconds: f64,
    /// What a first part whose picture did not come in time is handed to;
    /// with none, its text is dropped and a warning logged.
    pub on_timeout: Option<OnMmsTimeout>,
}

impl Default for ConfigureMmsOptions {
    fn default() -> Self {
        Self {
            timeout_seconds: TIMEOUT_SECONDS,
            on_timeout: None,
        }
    }
}

impl fmt::Debug for ConfigureMmsOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let on_timeout = if self.on_timeout.is_some() {
            "set"
        } else {
            "none"
        };
        f.debug_struct("ConfigureMmsOptions")
            .field("timeout_seconds", &self.timeout_seconds)
            .field("on_timeout", &on_timeout)
            .finish()
    }
}

/// What a webhook parsed without a timer gives
/// ([`VoiceMeUpSms::parse_inbound_untimed`](crate::VoiceMeUpSms::parse_inbound_untimed)).
#[doc(hidden)]
#[derive(Debug)]
pub enum Untimed {
    /// The message of the webhook, which joined no first part kept.
    Message(Box<InboundMessage>),
    /// The message of the second part of a split MMS, joined with the
    /// first's text, and the key the first was kept under: what Python's
    /// provider logs of the join.
    Joined(Box<InboundMessage>, String),
    /// The key the first part of a split MMS is kept under, for whoever
    /// times it.
    Kept(String),
}

/// A first part whose picture did not come in time, taken out
/// ([`VoiceMeUpSms::take_timed_out`](crate::VoiceMeUpSms::take_timed_out)).
#[doc(hidden)]
#[derive(Debug)]
pub struct TimedOut {
    /// The message of its text alone, its picture's fields left out.
    pub message: Result<InboundMessage, RoomKitError>,
    /// Its `source_number` as Python's `str()` writes it, `None` where the
    /// webhook has none: the sender Python's provider names as it drops
    /// the text.
    pub sender: Option<String>,
}

/// The first parts a provider keeps, and how it joins them.
pub(crate) struct Mms {
    state: Mutex<State>,
}

/// The first parts kept, by their key, and the configuration.
struct State {
    pending: HashMap<String, Pending>,
    options: ConfigureMmsOptions,
}

/// A first part kept: Python's `_PendingMMS`.
struct Pending {
    payload: Metadata,
    text: Value,
    channel_id: ChannelId,
}

impl Mms {
    /// No part kept, Python's configuration.
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                pending: HashMap::new(),
                options: ConfigureMmsOptions::default(),
            }),
        }
    }

    /// The state, even after a callback of another thread panicked while
    /// holding it: no callback runs under it.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Python's `configure_mms`: for the parts to come, and for the timers
    /// still running, which read it when they run out.
    pub(crate) fn configure(&self, options: ConfigureMmsOptions) {
        self.state().options = options;
    }

    /// Python's `parse_inbound(payload, channel_id)`: `None` for a first
    /// part, kept, and timed; the second part of a part kept with the
    /// first's text; else the message of `payload`.
    pub(crate) fn parse(
        self: &Arc<Self>,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Option<InboundMessage>, RoomKitError> {
        match self.parse_untimed(payload, channel_id)? {
            Untimed::Message(message) | Untimed::Joined(message, _) => Ok(Some(*message)),
            Untimed::Kept(key) => {
                self.time(key);
                Ok(None)
            }
        }
    }

    /// [`parse`](Self::parse) without the timer of a first part kept: the
    /// key it is kept under instead, for whoever times it.
    pub(crate) fn parse_untimed(
        &self,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Untimed, RoomKitError> {
        let key = key_of(payload);
        if is_wrapper(payload)? {
            let text = payload.get("message").cloned();
            let pending = Pending {
                payload: payload.clone(),
                text: text.unwrap_or_else(|| Value::from("")),
                channel_id: channel_id.clone(),
            };
            self.state().pending.insert(key.clone(), pending);
            tracing::debug!(target: TARGET, "VoiceMeUp MMS: buffered a first part");
            return Ok(Untimed::Kept(key));
        }
        let Some(pending) = self.state().pending.remove(&key) else {
            return inbound_message(payload, channel_id)
                .map(|message| Untimed::Message(Box::new(message)));
        };
        let mut joined = payload.clone();
        let hash_of = |payload: &Metadata| {
            let hash = payload.get("sms_hash").cloned();
            python_str(&hash.unwrap_or_else(|| Value::from("")))
        };
        let hashes = format!("{}+{}", hash_of(&pending.payload), hash_of(payload));
        joined.insert("message".to_owned(), pending.text);
        joined.insert("sms_hash".to_owned(), Value::from(hashes));
        tracing::debug!(target: TARGET, "VoiceMeUp MMS: joined a text and its picture");
        inbound_message(&joined, channel_id).map(|message| Untimed::Joined(Box::new(message), key))
    }

    /// The first part kept under `key`, taken out, as its timer hands it on.
    /// `None` once it is no longer kept: its picture came, or another timer
    /// took it.
    pub(crate) fn take_timed_out(&self, key: &str) -> Option<TimedOut> {
        let pending = self.state().pending.remove(key)?;
        let mut payload = pending.payload;
        for field in ATTACHMENT_FIELDS {
            payload.remove(field);
        }
        Some(TimedOut {
            message: inbound_message(&payload, &pending.channel_id),
            sender: payload.get("source_number").map(python_str),
        })
    }

    /// Starts the timer of the first part kept under `key`, on the runtime
    /// the call runs on; none outside any.
    fn time(self: &Arc<Self>, key: String) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mms = Arc::clone(self);
        drop(runtime.spawn(async move { mms.time_out(key).await }));
    }

    /// Python's `_handle_mms_timeout(key)`: once the configured time has
    /// passed, the first part still kept under `key`, if any, is handed as a
    /// text alone to the callback, or dropped with a warning.
    async fn time_out(self: Arc<Self>, key: String) {
        let seconds = self.state().options.timeout_seconds;
        tokio::time::sleep(duration_of(seconds)).await;
        let message = match self.take_timed_out(&key).map(|taken| taken.message) {
            None => return,
            Some(Ok(message)) => message,
            Some(Err(error)) => {
                tracing::error!(target: TARGET, "VoiceMeUp MMS timeout: the text is no message: {error}");
                return;
            }
        };
        let on_timeout = self.state().options.on_timeout.clone();
        let Some(on_timeout) = on_timeout else {
            tracing::warn!(
                target: TARGET,
                "VoiceMeUp MMS timeout: discarding an orphaned text (set on_timeout via \
                 configure_mms to handle this)"
            );
            return;
        };
        on_timeout(message).await;
    }
}

/// The key of the parts of one MMS, as Python's `_make_correlation_key`
/// writes it: `source_number`, `destination_number` and
/// `datetime_transmission`, each as Python's `str()` writes it, an empty
/// text where the webhook has none, joined by colons.
fn key_of(payload: &Metadata) -> String {
    let fields = [
        "source_number",
        "destination_number",
        "datetime_transmission",
    ];
    let written = fields.map(|field| payload.get(field).map(python_str).unwrap_or_default());
    written.join(":")
}

/// Whether `payload` is the first part of a split MMS, as Python's
/// `_is_mms_metadata_wrapper` tells it: its attachment's URL ends with
/// `.mms.html`, or its type is `text/html` and its URL holds `.mms.`.
///
/// # Errors
///
/// [`RoomKitError::Value`] for a URL Python reads as true that is no text,
/// whose reading Python's raises.
fn is_wrapper(payload: &Metadata) -> Result<bool, RoomKitError> {
    let url = match either(payload, URL_FIELDS) {
        (_, Some(Value::String(url))) => url,
        (field, Some(value)) if truthy(value) => return Err(no_text(field)),
        _ => return Ok(false),
    };
    let html = matches!(either(payload, TYPE_FIELDS).1, Some(Value::String(t)) if t == "text/html");
    Ok(url.ends_with(".mms.html") || (html && url.contains(".mms.")))
}

/// How long `seconds` lasts, as Python's `asyncio.sleep` waits it: none
/// below zero, and for ever beyond what a duration holds.
fn duration_of(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or(if seconds > 0.0 {
        Duration::MAX
    } else {
        Duration::ZERO
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{VoiceMeUpConfig, VoiceMeUpSms};

    use super::*;

    /// A first part parsed with no timer is kept under the key Python's
    /// `_make_correlation_key` writes, which its picture is joined under;
    /// once taken out, it is the message of its text alone, and it is taken
    /// once.
    #[test]
    fn a_first_part_parsed_untimed_is_kept_under_python_s_key_and_taken_once() {
        let config = VoiceMeUpConfig::new("desk", "placeholder-not-a-key", "+15145551234");
        let provider = VoiceMeUpSms::new(config).unwrap();
        let channel = ChannelId::new("sms-main").unwrap();
        let wrapper: Metadata = serde_json::from_value(json!({
            "sms_hash": "h1",
            "source_number": "14188050723",
            "destination_number": "14184805945",
            "datetime_transmission": "2026-01-28 14:00:00",
            "message": "Look at this photo!",
            "attachment": "https://clients.voicemeup.com/file/c3efc8a3.mms.html",
            "attachment_mime_type": "text/html",
        }))
        .unwrap();
        let kept = provider.parse_inbound_untimed(&wrapper, &channel).unwrap();
        let Untimed::Kept(key) = kept else {
            panic!("the first part is kept: {kept:?}");
        };
        assert_eq!(key, "14188050723:14184805945:2026-01-28 14:00:00");
        let mut picture = wrapper.clone();
        picture.insert(
            "attachment".to_owned(),
            json!("https://clients.voicemeup.com/a.jpg"),
        );
        picture.insert("attachment_mime_type".to_owned(), json!("image/jpeg"));
        let joined = provider.parse_inbound_untimed(&picture, &channel).unwrap();
        let Untimed::Joined(_, joined_under) = joined else {
            panic!("the picture joins the first part: {joined:?}");
        };
        assert_eq!(joined_under, key);
        provider.parse_inbound_untimed(&wrapper, &channel).unwrap();
        let taken = provider.take_timed_out(&key).unwrap();
        assert_eq!(taken.sender.as_deref(), Some("14188050723"));
        let message = taken.message.unwrap();
        assert_eq!(
            serde_json::to_value(&message.content).unwrap(),
            json!({"type": "text", "body": "Look at this photo!", "language": null})
        );
        assert!(!message.raw_payload.contains_key("attachment"));
        assert!(!message.raw_payload.contains_key("attachment_mime_type"));
        assert!(provider.take_timed_out(&key).is_none());
        let mut unsent = wrapper.clone();
        unsent.remove("source_number");
        let kept = provider.parse_inbound_untimed(&unsent, &channel).unwrap();
        let Untimed::Kept(key) = kept else {
            panic!("the first part is kept: {kept:?}");
        };
        assert_eq!(provider.take_timed_out(&key).unwrap().sender, None);
    }
}
