//! The relay source: Python's `BuzzRelaySource`. It holds the agent's
//! connection to the relay and hands on what it reads of one channel.

mod backoff;
mod closed;
mod connection;
mod failure;
mod frame;
mod handle;
mod invalid;
mod log;
pub(crate) mod pace;
pub(crate) mod proxy;
pub(crate) mod reach;
mod reader;
#[cfg(feature = "replay")]
mod replayed;
mod run;
mod socket;
pub(crate) mod state;
pub(crate) mod uri;
mod url;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::Stream;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub use self::log::BuzzLog;
use self::log::Lines;
use self::pace::Pace;
use self::reach::Reach;
#[cfg(feature = "replay")]
pub use self::replayed::BuzzReplay;
use self::run::{Binding, Runner, Setup, Stop};
pub use self::state::RelayStatus;
pub(crate) use self::state::Shared;
pub(crate) use self::url::{Split, quoted};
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
    /// An event the parser would read, handed on for the host's own: what
    /// Python's source hands its `parser`, with the agent's public key.
    /// Handed only by a source built [`with_own_parser`](BuzzRelay::with_own_parser).
    #[doc(hidden)]
    Unparsed {
        /// The event, verified.
        event: Value,
        /// The agent's public key, in hex.
        own_pubkey: String,
    },
    /// The status the source set, and its error then: what Python's
    /// source tells its listener, in its order among the events. Handed
    /// only by a source built [`with_statuses`](BuzzRelay::with_statuses).
    #[doc(hidden)]
    Status {
        /// The status set.
        status: RelayStatus,
        /// The error the source holds with it.
        error: Option<String>,
    },
    /// A line Python's source logs, in its order among the events: what a
    /// binding logs in Python's words. Handed only by a source built
    /// [`with_logs`](BuzzRelay::with_logs).
    #[doc(hidden)]
    Logged(BuzzLog),
}

/// The events of a started source, in the order the relay sent them: a
/// stream, which ends once the source stops.
#[derive(Debug)]
pub struct BuzzEvents {
    received: mpsc::UnboundedReceiver<BuzzEvent>,
    turns: Option<BuzzTurns>,
}

/// What the host of a source built [`with_host_turns`](BuzzRelay::with_host_turns)
/// says of each event handed on, once it handled it: a binding's.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct BuzzTurns(mpsc::UnboundedSender<Option<String>>);

impl BuzzTurns {
    /// The event handed on last is handled: the source reads the next. A
    /// `failure`, the words of what failed handling it, fails the
    /// connection: the source stands in error, and connects again, as
    /// Python's does where its parser or its emit raised.
    pub fn handled(&self, failure: Option<String>) {
        drop(self.0.send(failure));
    }
}

impl BuzzEvents {
    /// What the host says of each event handed on, where the source was
    /// built [`with_host_turns`](BuzzRelay::with_host_turns).
    #[doc(hidden)]
    #[must_use]
    pub fn turns(&self) -> Option<BuzzTurns> {
        self.turns.clone()
    }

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
    /// The last end begun, which [`close_now`](Self::close_now) hurries.
    ending: Mutex<Option<Ending>>,
    pace: Pace,
    reach: Reach,
}

/// An end begun: the stop it was asked by, and a receiver that sees its
/// sender dropped once the end is over.
#[derive(Clone, Debug)]
struct Ending {
    stop: Stop,
    over: watch::Receiver<()>,
}

/// A started source's task, and the runtime it runs on, where its stop
/// waits for it. Dropped, it asks the task to stop and ends it, and with it
/// the presence heartbeat and the connection.
#[derive(Debug)]
struct Running {
    stop: Stop,
    task: JoinHandle<()>,
    runtime: Handle,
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
    /// Python's words; a `WEBSOCKETS_MAX_REDIRECTS` that is no integer, in
    /// Python's words. An HTTP client the environment does not let build (a
    /// proxy variable that does not read) fails each post of a provider
    /// built over the source, as buzzkit's, which builds its client at each
    /// post; each connection reads the environment as websockets does.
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
            binding: Binding::default(),
            owner_pubkey,
        };
        Ok(Self {
            agent: Arc::new(agent),
            setup,
            kinds: None,
            shared: Arc::new(Shared::default()),
            running: Mutex::new(None),
            ending: Mutex::new(None),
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
    pub fn with_owner_commands(self) -> Self {
        self.set_owner_commands(true);
        self
    }

    /// Hands the owner's commands on from now on, or no more: Python's
    /// `on_owner_command` set, or set to `None`, while the source runs.
    #[doc(hidden)]
    pub fn set_owner_commands(&self, handed: bool) {
        self.shared.hand_owner_commands(handed);
    }

    /// The source handing on each event its parser would read, unparsed
    /// ([`BuzzEvent::Unparsed`]), for the host's own parser: Python's
    /// `parser`, which a binding calls. The host counts the messages its
    /// parser reads.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_own_parser(mut self) -> Self {
        self.setup.binding.own_parser = true;
        self
    }

    /// The source handing on each status it sets, and its error
    /// ([`BuzzEvent::Status`]), in its order among the events: what
    /// Python's source tells its listener, which a binding tells its own.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_statuses(mut self) -> Self {
        self.setup.binding.statuses = true;
        self
    }

    /// The source handing on each line Python's source logs beside its
    /// statuses ([`BuzzEvent::Logged`]), in its order among the events:
    /// what a binding logs in Python's words. The source traces each line
    /// all the same.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_logs(mut self) -> Self {
        self.setup.binding.logs = true;
        self
    }

    /// The source reading the next event of its subscription once the host
    /// handled the one it handed on ([`BuzzTurns::handled`]), as Python's
    /// loop awaits its parser, its emit and its callbacks: a binding's.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_host_turns(mut self) -> Self {
        self.setup.binding.turns = true;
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
        let runtime = Handle::try_current()
            .map_err(|_| refused("the source starts within a Tokio runtime"))?;
        let (events, received) = mpsc::unbounded_channel();
        let (turns, handled) = if self.setup.binding.turns {
            let (turns, handled) = mpsc::unbounded_channel();
            (
                Some(BuzzTurns(turns)),
                Some(tokio::sync::Mutex::new(handled)),
            )
        } else {
            (None, None)
        };
        let stop = Stop::new();
        let lines = Lines {
            channel: self.setup.channel_id.clone(),
            handed: self.setup.binding.logs.then(|| events.clone()),
        };
        let runner = Runner {
            agent: Arc::clone(&self.agent),
            setup: Arc::new(self.started_setup()),
            shared: Arc::clone(&self.shared),
            pace: self.pace.clone(),
            reach: self.reach.clone(),
            events,
            lines,
            turns: handled,
            stop: stop.clone(),
        };
        *running = Some(Running {
            stop,
            task: runtime.spawn(runner.run()),
            runtime,
        });
        Ok(BuzzEvents { received, turns })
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
    /// Once begun, the stop runs to its end: one whose caller stops waiting
    /// for it still says its goodbye and closes, as Python's closes its
    /// client however its stop ends.
    ///
    /// A source that ended by itself keeps its error, as Python's does: one
    /// the relay closed with 1008 is stopped, its error the community
    /// deleted.
    pub async fn stop(&self) {
        self.stopping().await;
    }

    /// [`stop`](Self::stop), begun here, before it is awaited: for a
    /// binding, whose caller may never await it.
    #[doc(hidden)]
    pub fn stopping(&self) -> impl Future<Output = ()> + Send + 'static {
        Self::waited(self.ending(Stop::ask))
    }

    /// Closes a started source's connection without its goodbye: what
    /// Python's `start()` does as it is cancelled, which closes its client
    /// and says neither offline nor its leave. A binding's, whose start was
    /// cancelled; otherwise as [`stop`](Self::stop), begun here, before it
    /// is awaited.
    #[doc(hidden)]
    pub fn close(&self) -> impl Future<Output = ()> + Send + 'static {
        Self::waited(self.ending(Stop::ask_close))
    }

    /// Closes the connection now and returns once it is closed: what
    /// Python's stop does as it is cancelled, its client closed before the
    /// cancellation goes on. The end a stop began skips the rest of its
    /// goodbye, ends its subscription and closes; a started source no stop
    /// ended closes as [`close`](Self::close) does. A binding's, whose stop
    /// was cut; begun here, before it is awaited.
    #[doc(hidden)]
    pub fn close_now(&self) -> impl Future<Output = ()> + Send + 'static {
        let closing = self.ending(Stop::ask_close);
        let hurried = if closing.is_some() {
            None
        } else {
            self.ending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        };
        if let Some(hurried) = &hurried {
            hurried.stop.hurry();
        }
        async move {
            Self::waited(closing).await;
            if let Some(mut hurried) = hurried {
                // No value is ever sent: this returns once the end is over.
                drop(hurried.over.changed().await);
            }
        }
    }

    /// Asks a started source's task to end, as `ask` asks it, and waits for
    /// that end in a task of its own on the source's runtime: what is
    /// begun ends, whoever waits for it.
    fn ending(&self, ask: fn(&Stop)) -> Option<JoinHandle<()>> {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(running) = running else {
            self.shared.stopped_untold();
            return None;
        };
        // Asked before the status is set: the task, which reads the stop
        // once the status is locked, sets none after it.
        ask(&running.stop);
        self.shared.stopped_untold();
        let (over, ending) = watch::channel(());
        *self.ending.lock().unwrap_or_else(PoisonError::into_inner) = Some(Ending {
            stop: running.stop.clone(),
            over: ending,
        });
        let runtime = running.runtime.clone();
        Some(runtime.spawn(Self::end_of(running, Arc::clone(&self.shared), over)))
    }

    /// Waits for `running`'s task to end, a minute at most, then ends it;
    /// `over` is dropped once it ended.
    async fn end_of(mut running: Running, shared: Arc<Shared>, over: watch::Sender<()>) {
        let ended = tokio::time::timeout(STOP_PATIENCE, &mut running.task).await;
        if ended.is_err() {
            running.task.abort();
            // Aborted, the task does not reach its end, where the error is
            // cleared.
            shared.ended_untold();
        }
        drop(over);
    }

    /// Returns once `ending`, an end begun, is over.
    async fn waited(ending: Option<JoinHandle<()>>) {
        if let Some(ending) = ending {
            drop(ending.await);
        }
    }

    /// The source as a replay of recorded cases drives it, outside this
    /// crate's tests: its clock and its waits `replay`'s, which keeps each
    /// wait and takes it as its script says.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    #[must_use]
    pub fn replaying(mut self, replay: &BuzzReplay) -> Self {
        self.pace = replay.pace();
        self
    }

    /// The source whose bridge waits `read` at most for each phase of a
    /// request, in place of buzzkit's 20 seconds: a replay's, whose fake
    /// stays silent. A source not started, no provider built over it yet.
    ///
    /// # Errors
    ///
    /// A provider built over the source already.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn answered_within(mut self, read: Duration) -> Result<Self, ProviderError> {
        let config = &self.setup.config;
        let bridge =
            crate::bridge::Bridge::reading_for(&config.relay_url, &config.private_key, read);
        let agent = Arc::get_mut(&mut self.agent);
        let agent = agent.ok_or_else(|| refused("a provider is built over the source already"))?;
        agent.bridge = bridge;
        Ok(self)
    }

    /// Returns once the source handled `count` events of its
    /// subscriptions since it was built: what a replay's fake waits on
    /// before it sends the next.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub async fn until_handled(&self, count: usize) {
        self.shared.until_handled(count).await;
    }

    /// How many statuses the source handed on since it was built
    /// ([`with_statuses`](Self::with_statuses)): what a replay waits for its
    /// host to have told before it stops the source, the host telling them
    /// as it reads them.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    #[must_use]
    pub fn statuses_handed(&self) -> usize {
        self.shared.statuses_handed()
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
