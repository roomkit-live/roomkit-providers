//! The provider: Python's `BuzzProvider`, the core's `BuzzRelayProvider`
//! over the HTTP bridge of the relay source it is built on.

use std::sync::{Arc, Weak};

use roomkit::providers::buzz::BuzzRelayProvider;
use roomkit::{ChannelError, RoomKitError};
use roomkit_core::model::{EventContent, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{failed, final_refusal, python_str};
use serde_json::Value;

use crate::BuzzRelay;
use crate::agent::Agent;
use crate::bridge::str_of;
use crate::json::{member, truthy};

/// The provider's name: Python's.
const NAME: &str = "buzz";

/// What a send gave: its result, and the warning Python's provider logs of
/// it, if any.
pub(crate) type Warned = (ProviderResult, Option<String>);

/// A room's events posted to Buzz channels through the HTTP bridge of a
/// relay source, as its agent: Python's `BuzzProvider`. It sends whether
/// the source is started or not, and while its WebSocket connects again;
/// once the source is dropped, it sends no more (`buzz_not_ready`), as
/// Python's provider whose source has no client.
///
/// ```no_run
/// use roomkit::{BuzzChannelOptions, TransportProvider, buzz_channel};
/// use roomkit_core::model::ChannelId;
/// use roomkit_providers_buzz::{Buzz, BuzzConfig, BuzzRelay};
///
/// # fn build() -> Result<(), Box<dyn std::error::Error>> {
/// let channel_id = ChannelId::new("buzz")?;
/// let relay_channel = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d";
/// let relay = BuzzRelay::new(BuzzConfig::from_env()?, channel_id.clone(), relay_channel)?;
/// let provider = TransportProvider::buzz(Buzz::new(&relay));
/// let options = BuzzChannelOptions { provider: Some(provider) };
/// let channel = buzz_channel(channel_id, options);
/// # drop(channel);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Buzz {
    agent: Weak<Agent>,
}

impl Buzz {
    /// The provider that sends as `relay`'s agent, on its relay.
    #[must_use]
    pub fn new(relay: &BuzzRelay) -> Self {
        Self::over(Arc::downgrade(relay.agent()))
    }

    /// The provider that sends as `agent`, while it is held.
    pub(crate) const fn over(agent: Weak<Agent>) -> Self {
        Self { agent }
    }

    /// Posts the event `signed` builds, as `agent`: the result buzzkit's
    /// answer gives, or the words of what it raised, with the warning
    /// Python's provider logs of it, which `failed_as` starts, Python's
    /// words of the call, then `str()` of the exception: none where httpx's
    /// has none, whose type the result names.
    async fn posted(
        agent: &Agent,
        signed: Result<nostr::Event, String>,
        failed_as: &str,
    ) -> Result<Warned, ChannelError> {
        let posted = match signed {
            Ok(event) => agent.bridge.posted(&agent.signer, &event).await,
            Err(words) => Err(words),
        };
        match posted {
            Ok(answer) => Ok((answered(&answer)?, None)),
            Err(words) => {
                let warning = format!("{failed_as}: {}", str_of(&words));
                Ok((failed(words), Some(warning)))
            }
        }
    }

    /// [`send`](BuzzRelayProvider::send), with the warning Python's
    /// provider logs of a request that failed, which this crate's `send`
    /// logs: for a host that logs it itself, where Python logs it.
    ///
    /// # Errors
    ///
    /// As [`send`](BuzzRelayProvider::send).
    #[doc(hidden)]
    pub async fn send_warned(&self, event: &RoomEvent, to: &str) -> Result<Warned, ChannelError> {
        let Some(agent) = self.agent.upgrade() else {
            return Ok((failed("buzz_not_ready"), None));
        };
        let text = text_of(&event.content);
        if text.is_empty() {
            return Ok((final_refusal("empty_message"), None));
        }
        let signed = agent.signer.message(to, text, reply_root(event));
        Self::posted(&agent, signed, "Buzz send failed").await
    }

    /// [`send_reaction`](BuzzRelayProvider::send_reaction), with the
    /// warning Python's provider logs, as [`send_warned`](Self::send_warned).
    ///
    /// # Errors
    ///
    /// As [`send_reaction`](BuzzRelayProvider::send_reaction).
    #[doc(hidden)]
    pub async fn send_reaction_warned(
        &self,
        target_event_id: &str,
        emoji: &str,
    ) -> Result<Warned, ChannelError> {
        let Some(agent) = self.agent.upgrade() else {
            return Ok((failed("buzz_not_ready"), None));
        };
        let signed = agent.signer.reaction(target_event_id, emoji);
        Self::posted(&agent, signed, "Buzz reaction failed").await
    }

    /// [`remove_reaction`](BuzzRelayProvider::remove_reaction), with the
    /// warning Python's provider logs, as [`send_warned`](Self::send_warned).
    ///
    /// # Errors
    ///
    /// As [`remove_reaction`](BuzzRelayProvider::remove_reaction).
    #[doc(hidden)]
    pub async fn remove_reaction_warned(
        &self,
        reaction_event_id: &str,
    ) -> Result<Warned, ChannelError> {
        let Some(agent) = self.agent.upgrade() else {
            return Ok((failed("buzz_not_ready"), None));
        };
        let signed = agent.signer.removed_reaction(reaction_event_id);
        Self::posted(&agent, signed, "Buzz reaction removal failed").await
    }
}

/// The result `warned` gives, its warning logged.
fn logged(warned: Result<Warned, ChannelError>) -> Result<ProviderResult, ChannelError> {
    let (result, warning) = warned?;
    if let Some(warning) = warning {
        tracing::warn!("{warning}");
    }
    Ok(result)
}

impl BuzzRelayProvider for Buzz {
    fn name(&self) -> &str {
        NAME
    }

    /// Posts `event` to the Buzz channel `to`, a relay channel's UUID: its
    /// text, a reply to the event its `channel_data.thread_id` names where
    /// that is an event id (64 hex digits). An event with no text sends
    /// nothing (`empty_message`).
    ///
    /// # Errors
    ///
    /// An answer whose `event_id` is no text, which Python's result does
    /// not take either.
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        logged(self.send_warned(event, to).await)
    }

    /// Adds the reaction `emoji` to the relay event `target_event_id`.
    async fn send_reaction(
        &self,
        target_event_id: &str,
        emoji: &str,
    ) -> Result<ProviderResult, ChannelError> {
        logged(self.send_reaction_warned(target_event_id, emoji).await)
    }

    /// Retracts the agent's reaction `reaction_event_id`.
    async fn remove_reaction(
        &self,
        reaction_event_id: &str,
    ) -> Result<ProviderResult, ChannelError> {
        logged(self.remove_reaction_warned(reaction_event_id).await)
    }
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

/// The event `channel_data.thread_id` names, where it is one: 64 hex
/// digits, in either case.
fn reply_root(event: &RoomEvent) -> Option<&str> {
    let thread_id = event.channel_data.get("thread_id")?.as_str()?;
    let hex = thread_id.bytes().all(|byte| byte.is_ascii_hexdigit());
    (thread_id.len() == 64 && hex).then_some(thread_id)
}

/// The relay's answer to a posted event as a result: Python's `_answered`.
/// An event it did not accept fails with its reason, or `not_accepted`
/// where it gives none; an answer that is no JSON object says no more than
/// one without `accepted`.
fn answered(answer: &Value) -> Result<ProviderResult, ChannelError> {
    let empty = Value::Object(serde_json::Map::new());
    let answer = if answer.is_object() { answer } else { &empty };
    let event_id = match member(answer, "event_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(other) => {
            let said = format!("the bridge's answer names an event_id that is no text: {other}");
            return Err(ChannelError::from(RoomKitError::Value(said)));
        }
    };
    let accepted = member(answer, "accepted").is_some_and(truthy);
    if accepted {
        return Ok(ProviderResult {
            provider_message_id: event_id,
            ..ProviderResult::new(true)
        });
    }
    let reason = member(answer, "message").filter(|message| truthy(message));
    let reason = reason.map(python_str).filter(|reason| !reason.is_empty());
    Ok(ProviderResult {
        provider_message_id: event_id,
        error: Some(reason.unwrap_or_else(|| "not_accepted".to_owned())),
        ..ProviderResult::new(false)
    })
}
