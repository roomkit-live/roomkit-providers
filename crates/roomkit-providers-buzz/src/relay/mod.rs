//! The relay source: Python's `BuzzRelaySource`. It holds the agent's
//! connection to the relay and hands on what it reads of one channel.

mod backoff;
mod connection;
mod failure;
mod frame;
mod handle;
pub(crate) mod pace;
pub(crate) mod proxy;
pub(crate) mod reach;
mod reader;
mod run;
mod socket;
pub(crate) mod state;
pub(crate) mod uri;
mod url;

use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::Stream;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use self::pace::Pace;
use self::reach::Reach;
use self::run::{Runner, Setup, Stop};
pub use self::state::RelayStatus;
pub(crate) use self::state::Shared;
use crate::agent::Agent;
use crate::readers::{
    BuzzParser, BuzzReaction, KIND_DELETION, KIND_REACTION, KIND_STREAM_MESSAGE,
    default_message_parser,
};
use crate::{BuzzConfig, refused};

/// How long a stop waits for the source's goodbye: its offline presence
/// and its leave, each answered within 20 seconds, then its close, within
/// 10.
const STOP_PATIENCE: Duration = Duration::from_secs(60);

/// What a relay source hands on.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message is what a source hands on most: boxed, each would cost an allocation"
)]
#[non_exhaustive]
pub enum BuzzEvent {
    /// A message the parser read: what Python's source emits for the kit
    /// to process.
    Message(InboundMessage),
    /// A reaction added or retracted: what Python's source hands
    /// `on_event`. Handed only by a source built
    /// [`with_reactions`](BuzzRelay::with_reactions).
    Reaction(BuzzReaction),
    /// The owner's control command, `shutdown`, `cancel` or `rotate`, and
    /// its event: what Python's source hands `on_owner_command`. Handed
    /// only by a source built
    /// [`with_owner_commands`](BuzzRelay::with_owner_commands).
    OwnerCommand {
        /// The command, without its `!`.
        command: String,
        /// The event that gave it, verified.
        event: Value,
    },
}

/// The events of a started source, in the order the relay sent them: a
/// stream, which ends once the source stops.
#[derive(Debug)]
pub struct BuzzEvents {
    received: mpsc::UnboundedReceiver<BuzzEvent>,
}

impl BuzzEvents {
    /// The next event; `None` once the source stopped.
    pub async fn recv(&mut self) -> Option<BuzzEvent> {
        self.received.recv().await
    }

    /// The next event already received, if any.
    pub fn try_recv(&mut self) -> Option<BuzzEvent> {
        self.received.try_recv().ok()
    }
}

impl Stream for BuzzEvents {
    type Item = BuzzEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<BuzzEvent>> {
        self.received.poll_recv(cx)
    }
}

/// The agent's connection to a Buzz relay, reading one of its channels:
/// Python's `BuzzRelaySource`. A [`Buzz`](crate::Buzz) provider built over
/// it sends as the same agent.
///
/// Once started, it connects, authenticates (NIP-42), joins the channel as
/// a bot where the configuration says so, announces the agent online every
/// 30 seconds where it says so, and subscribes to the channel's events: of
/// kind 9, or those [`with_kinds`](Self::with_kinds) names. It connects
/// again after 1 second, then twice as long each time up to 30; after 1
/// second again once a connection lasted 30 seconds, or the relay
/// restarted (close 1012); never after the relay closed with 1008 (the
/// community is deleted), its status then [`RelayStatus::Error`].
///
/// The relay is not trusted: an event whose id and signature do not
/// verify is dropped, with a warning, before anything else reads it.
///
/// It reaches the relay as Python's websockets does: through the proxy the
/// environment names for it at each connection (`ws_proxy` or `wss_proxy`,
/// `socks_proxy`, `https_proxy`, then `http_proxy` for a `ws://` relay;
/// `no_proxy` exempts it), and following a redirect of the upgrade up to
/// 10 connections (`WEBSOCKETS_MAX_REDIRECTS`), never from `wss://` to
/// `ws://`. A SOCKS proxy, and an `https` proxy (one reached over TLS),
/// fail the connection.
///
/// ```no_run
/// use roomkit_core::model::ChannelId;
/// use roomkit_providers_buzz::{BuzzConfig, BuzzEvent, BuzzRelay};
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let relay_channel = "6f1c2b9e-4d3a-4f5b-8c7d-0e1f2a3b4c5d";
/// let relay = BuzzRelay::new(BuzzConfig::from_env()?, ChannelId::new("buzz")?, relay_channel)?;
/// let mut events = relay.start()?;
/// while let Some(event) = events.recv().await {
///     if let BuzzEvent::Message(message) = event {
///         println!("{}: {:?}", message.sender_id, message.content);
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct BuzzRelay {
    agent: Arc<Agent>,
    setup: Setup,
    /// The kinds [`with_kinds`](Self::with_kinds) names: Python's `kinds`.
    kinds: Option<Vec<u16>>,
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
    pace: Pace,
    reach: Reach,
}

/// A started source's task. Dropped, it asks the task to stop and ends
/// it, and with it the presence heartbeat and the connection.
#[derive(Debug)]
struct Running {
    stop: Stop,
    task: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.ask();
        self.task.abort();
    }
}

impl BuzzRelay {
    /// The source of the agent `config` names, reading the relay channel
    /// `relay_channel_id` (its UUID) into the channel `channel_id`
    /// (Python's `channel_id`, `"buzz"` by default), with the default
    /// message parser. It connects once started.
    ///
    /// # Errors
    ///
    /// A secret key that is no key and an owner that is no public key, in
    /// Python's words; an HTTP client that cannot be built from the
    /// environment (a proxy variable that does not read); a
    /// `WEBSOCKETS_MAX_REDIRECTS` that is no integer, in Python's words.
    pub fn new(
        config: BuzzConfig,
        channel_id: ChannelId,
        relay_channel_id: impl Into<String>,
    ) -> Result<Self, ProviderError> {
        let owner_pubkey = config.owner()?;
        let agent = Agent::new(&config)?;
        let reach = Reach::of_the_environment().map_err(refused)?;
        let parser = default_message_parser(channel_id.clone(), config.ignore_own);
        let setup = Setup {
            config,
            channel_id,
            relay_channel_id: relay_channel_id.into(),
            kinds: Vec::new(),
            parser,
            reactions: false,
            owner_commands: false,
            owner_pubkey,
        };
        Ok(Self {
            agent: Arc::new(agent),
            setup,
            kinds: None,
            shared: Arc::new(Shared::default()),
            running: Mutex::new(None),
            pace: Pace::default(),
            reach,
        })
    }

    /// The source subscribing to the events of `kinds` instead: Python's
    /// `kinds`. A parser that reads them goes with them
    /// ([`with_parser`](Self::with_parser)): the default one reads chat
    /// messages only. No kinds subscribe to chat messages, reactions
    /// handed on or not, as buzzkit's `kinds or [9]`.
    #[must_use]
    pub fn with_kinds(mut self, kinds: Vec<u16>) -> Self {
        self.kinds = Some(kinds);
        self
    }

    /// The source reading each event with `parser` instead: Python's
    /// `parser`, as [`huddle_announcement_parser`](crate::huddle_announcement_parser).
    #[must_use]
    pub fn with_parser(mut self, parser: BuzzParser) -> Self {
        self.setup.parser = parser;
        self
    }

    /// The source handing on each reaction added or retracted
    /// ([`BuzzEvent::Reaction`]), the agent's own left out where the
    /// configuration ignores them: Python's `on_event`. Where no kinds are
    /// named, it subscribes to chat messages, reactions and deletions.
    #[must_use]
    pub const fn with_reactions(mut self) -> Self {
        self.setup.reactions = true;
        self
    }

    /// The source handing on the owner's commands
    /// ([`BuzzEvent::OwnerCommand`]): Python's `on_owner_command`. The host
    /// then answers each, `shutdown` among them, which otherwise stops the
    /// source. A command is the owner's where the configuration's
    /// attestation proves the owner, else where its `owner_pubkey` names
    /// them; none is obeyed while neither does, or where the configuration
    /// obeys none.
    #[must_use]
    pub const fn with_owner_commands(mut self) -> Self {
        self.setup.owner_commands = true;
        self
    }

    /// The source's name: Python's `buzz:<channel_id>`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("buzz:{}", self.setup.channel_id)
    }

    /// The channel the source's messages arrive on.
    #[must_use]
    pub const fn channel_id(&self) -> &ChannelId {
        &self.setup.channel_id
    }

    /// The agent's public key, in hex.
    #[must_use]
    pub fn pubkey(&self) -> String {
        self.agent.signer.public_key()
    }

    /// Where the source stands.
    #[must_use]
    pub fn status(&self) -> RelayStatus {
        self.shared.status()
    }

    /// Why the source stands in [`RelayStatus::Error`]: what its last
    /// connection failed with.
    #[must_use]
    pub fn error(&self) -> Option<String> {
        self.shared.error()
    }

    /// How many messages the source handed on since it was built.
    #[must_use]
    pub fn messages_received(&self) -> u64 {
        self.shared.messages_received()
    }

    pub(crate) const fn agent(&self) -> &Arc<Agent> {
        &self.agent
    }

    /// Connects to the relay and reads the channel: the events it hands on
    /// from then on, until [`stop`](Self::stop).
    ///
    /// # Errors
    ///
    /// A source started already, or started outside a Tokio runtime.
    pub fn start(&self) -> Result<BuzzEvents, ProviderError> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if running
            .as_ref()
            .is_some_and(|running| !running.task.is_finished())
        {
            return Err(refused("the source is started already"));
        }
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| refused("the source starts within a Tokio runtime"))?;
        let (events, received) = mpsc::unbounded_channel();
        let stop = Stop::new();
        let runner = Runner {
            agent: Arc::clone(&self.agent),
            setup: Arc::new(self.started_setup()),
            shared: Arc::clone(&self.shared),
            pace: self.pace.clone(),
            reach: self.reach.clone(),
            events,
            stop: stop.clone(),
        };
        *running = Some(Running {
            stop,
            task: runtime.spawn(runner.run()),
        });
        Ok(BuzzEvents { received })
    }

    /// What a started source reads: the kinds it subscribes to.
    fn started_setup(&self) -> Setup {
        Setup {
            kinds: subscribed_kinds(self.kinds.as_deref(), self.setup.reactions),
            ..self.setup.clone()
        }
    }

    /// Stops the source: Python's `stop()`. On a connection open, it says
    /// the agent is offline where it announces its presence, leaves the
    /// channel where the configuration says so, ends its subscription and
    /// closes, each answer awaited as buzzkit awaits it. It waits a minute
    /// at most, then ends the connection without waiting.
    ///
    /// A source that ended by itself keeps its error, as Python's does: one
    /// the relay closed with 1008 is stopped, its error the community
    /// deleted.
    pub async fn stop(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut running) = running else {
            self.shared.stopped_untold();
            return;
        };
        // Asked before the status is set: the task, which reads the stop
        // once the status is locked, sets none after it.
        running.stop.ask();
        self.shared.stopped_untold();
        let ended = tokio::time::timeout(STOP_PATIENCE, &mut running.task).await;
        if ended.is_err() {
            running.task.abort();
            // Aborted, the task does not reach its end, where the error is
            // cleared.
            self.shared.ended_untold();
        }
    }

    /// Returns once a started source's task ended: it stopped itself, or
    /// the relay closed for good.
    #[cfg(test)]
    pub(crate) async fn ended(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut running) = running {
            drop((&mut running.task).await);
        }
    }

    /// The source's status, shared with its task: a test's.
    #[cfg(test)]
    pub(crate) fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// The source on `pace`'s clock and waits: a test's.
    #[cfg(test)]
    pub(crate) fn paced(mut self, pace: Pace) -> Self {
        self.pace = pace;
        self
    }

    /// The source reaching the relay as `reach` says: a test's.
    #[cfg(test)]
    pub(crate) fn reached(mut self, reach: Reach) -> Self {
        self.reach = reach;
        self
    }

    /// Tells each change of the status to `listener`, as Python's source
    /// tells its listener: a test's.
    #[cfg(test)]
    pub(crate) fn listened(&self, listener: state::Listener) {
        self.shared.listen(listener);
    }

    /// The agent, to point its bridge at a test's fake: a source not
    /// started, no provider built over it yet.
    #[cfg(test)]
    pub(crate) fn agent_mut(&mut self) -> &mut Agent {
        Arc::get_mut(&mut self.agent).expect("no provider is built over the source yet")
    }
}

/// The kinds a source subscribes to, of the kinds `named` and whether it
/// hands `reactions` on, as Python decides them: chat messages, reactions
/// and deletions where none are named and reactions are handed on
/// (`BuzzRelaySource`); the kinds named, chat messages where those are
/// none (buzzkit's `kinds or [9]`).
fn subscribed_kinds(named: Option<&[u16]>, reactions: bool) -> Vec<u16> {
    match named {
        None if reactions => vec![KIND_STREAM_MESSAGE, KIND_REACTION, KIND_DELETION],
        Some(named) if !named.is_empty() => named.to_vec(),
        None | Some(_) => vec![KIND_STREAM_MESSAGE],
    }
}

impl Drop for BuzzRelay {
    /// Ends a started source's task, without its goodbye: the providers
    /// built over it send no more.
    fn drop(&mut self) {
        self.shared.ended_untold();
        let running = self
            .running
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        drop(running.take());
    }
}

#[cfg(test)]
mod tests {
    use super::subscribed_kinds;

    #[test]
    fn the_kinds_subscribed_to_are_python_s() {
        assert_eq!(subscribed_kinds(None, false), [9]);
        assert_eq!(subscribed_kinds(None, true), [9, 7, 5]);
        assert_eq!(subscribed_kinds(Some(&[]), false), [9]);
        assert_eq!(subscribed_kinds(Some(&[]), true), [9]);
        assert_eq!(subscribed_kinds(Some(&[40002]), true), [40002]);
    }
}
