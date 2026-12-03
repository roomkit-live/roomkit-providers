//! A started relay source's task: Python's `BuzzRelaySource.start`, its
//! loop of connections, and what it does with each event the relay sends.

use std::sync::Arc;

use roomkit_core::model::ChannelId;
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;

use super::backoff::{Backoff, LASTING_CONNECTION};
use super::connection::{Connection, Item};
use super::failure;
use super::log::{BuzzLog, Lines, str_of};
use super::pace::Pace;
use super::reach::Reach;
use super::state::{RelayStatus, Shared};
use crate::agent::Agent;
use crate::readers::BuzzParser;
use crate::{BuzzConfig, BuzzEvent};

/// How often the agent says it is online: buzzkit's cadence, safe on every
/// relay.
const PRESENCE_INTERVAL: f64 = 30.0;

/// The close a relay sends when it restarts: the backoff starts again.
const GRACEFUL_RESTART: u16 = 1012;

/// The close Block's relay sends once the community is deleted: nothing is
/// left to connect to.
const COMMUNITY_DELETED: u16 = 1008;

/// What a relay source reads, fixed once it is built.
#[derive(Clone)]
pub(crate) struct Setup {
    pub(crate) config: BuzzConfig,
    pub(crate) channel_id: ChannelId,
    pub(crate) relay_channel_id: String,
    /// The kinds the source subscribes to, once started.
    pub(crate) kinds: Vec<u16>,
    pub(crate) parser: BuzzParser,
    /// Whether reactions are handed on: Python's `on_event`.
    pub(crate) reactions: bool,
    /// What a binding asks of the source beside.
    pub(crate) binding: Binding,
    /// The owner the configuration names, read.
    pub(crate) owner_pubkey: Option<String>,
}

/// What a binding asks of a source, which a host of the crate does not.
#[derive(Clone, Copy, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own, which a binding sets apart from the others"
)]
pub(crate) struct Binding {
    /// Whether the events the parser would read are handed on unparsed,
    /// for the host's own: Python's `parser`.
    pub(crate) own_parser: bool,
    /// Whether each status set is handed on: what Python's source tells its
    /// listener.
    pub(crate) statuses: bool,
    /// Whether the source reads the next event once the host handled the
    /// one handed on: Python's loop, which awaits each.
    pub(crate) turns: bool,
    /// Whether each line Python's source logs is handed on.
    pub(crate) logs: bool,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("config", &self.config)
            .field("channel_id", &self.channel_id)
            .field("relay_channel_id", &self.relay_channel_id)
            .field("kinds", &self.kinds)
            .field("reactions", &self.reactions)
            .field("binding", &self.binding)
            .finish_non_exhaustive()
    }
}

/// Asks a started source to stop, and tells whether it was, and how.
#[derive(Clone, Debug)]
pub(crate) struct Stop(watch::Sender<Asked>);

/// What a started source was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    /// Nothing: it runs.
    Nothing,
    /// To stop, its goodbye said: Python's `stop()`.
    Stop,
    /// To close the connection without its goodbye: Python's `start()`
    /// cancelled, which closes its client and says nothing.
    Close,
    /// A stop whose caller was cut: the rest of its goodbye skipped, its
    /// subscription ended and the connection closed now, as Python's stop
    /// cancelled during its goodbye closes its client.
    Hurried,
}

impl Stop {
    pub(crate) fn new() -> Self {
        Self(watch::Sender::new(Asked::Nothing))
    }

    pub(crate) fn ask(&self) {
        self.asking(Asked::Stop);
    }

    /// Asks the source to close its connection without its goodbye, unless
    /// a stop was asked already.
    pub(crate) fn ask_close(&self) {
        self.asking(Asked::Close);
    }

    /// Asks a stop already asked to skip the rest of its goodbye and close
    /// now; a source asked nothing yet closes without its goodbye, as
    /// [`ask_close`](Self::ask_close) asks.
    pub(crate) fn hurry(&self) {
        self.0.send_if_modified(|was| {
            let hurried = match *was {
                Asked::Nothing => Asked::Close,
                Asked::Stop => Asked::Hurried,
                Asked::Close | Asked::Hurried => return false,
            };
            *was = hurried;
            true
        });
    }

    fn asking(&self, asked: Asked) {
        self.0.send_if_modified(|was| {
            let ask = *was == Asked::Nothing;
            if ask {
                *was = asked;
            }
            ask
        });
    }

    pub(crate) fn asked(&self) -> bool {
        *self.0.borrow() != Asked::Nothing
    }

    /// Whether the source was asked to close without its goodbye.
    fn closes_only(&self) -> bool {
        *self.0.borrow() == Asked::Close
    }

    /// Returns once the stop is hurried.
    async fn hurried(&self) {
        let mut asked = self.0.subscribe();
        drop(asked.wait_for(|asked| *asked == Asked::Hurried).await);
    }

    /// Returns once a stop is asked.
    pub(crate) async fn wait(&self) {
        let mut asked = self.0.subscribe();
        drop(asked.wait_for(|asked| *asked != Asked::Nothing).await);
    }
}

/// How a connection's subscription ended.
enum Ended {
    /// A stop was asked from outside.
    Stopped,
    /// The owner's `!shutdown` stopped the source, its goodbye said.
    StoppedItself,
    /// The relay ended it, or the connection.
    Lost,
    /// Reading an event failed: the parser's words.
    Failed(String),
}

/// How a connection ended: the code the relay closed it with, where it
/// did, and when it was made, on the source's monotonic clock, where it
/// was.
struct Closed {
    code: Option<u16>,
    made_at: Option<f64>,
}

/// The presence heartbeat's task, ended once its handle is dropped: with
/// the source's task, aborted where the source is dropped, it would
/// otherwise go on announcing the agent online, its connection kept open.
struct Heartbeat(JoinHandle<()>);

impl Heartbeat {
    /// Ends the heartbeat, and waits until it ended.
    async fn ended(mut self) {
        self.0.abort();
        drop((&mut self.0).await);
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A started source's task.
pub(crate) struct Runner {
    pub(crate) agent: Arc<Agent>,
    pub(crate) setup: Arc<Setup>,
    pub(crate) shared: Arc<Shared>,
    pub(crate) pace: Pace,
    pub(crate) reach: Reach,
    pub(crate) events: mpsc::UnboundedSender<BuzzEvent>,
    /// Where the lines Python's source logs go.
    pub(crate) lines: Lines,
    /// What the host says of each event handed on, where it takes turns:
    /// the words of its failure, or none.
    pub(crate) turns: Option<Mutex<mpsc::UnboundedReceiver<Option<String>>>>,
    pub(crate) stop: Stop,
}

impl Runner {
    /// The source's loop: connect, read, and connect again after a backoff
    /// until stopped, or until the relay closes for good.
    pub(crate) async fn run(self) {
        self.status(RelayStatus::Connecting, None);
        let started_at = (self.pace.now)();
        let owner = self.owner();
        if let Some(owner) = &owner {
            let owner = owner.get(..8).unwrap_or_default().to_owned();
            self.lines.log(BuzzLog::OwnerCommandsArmed { owner });
        }
        let mut backoff = Backoff::new();
        while !self.stop.asked() {
            let closed = self.connection(owner.as_deref(), started_at).await;
            if closed.code == Some(COMMUNITY_DELETED) {
                self.end_for_deleted_community();
                return;
            }
            if self.stop.asked() {
                break;
            }
            self.status(RelayStatus::Reconnecting, None);
            let restarted = closed.code == Some(GRACEFUL_RESTART);
            let wait = backoff.after(restarted, self.lasted(closed.made_at));
            tokio::select! {
                () = (self.pace.backoff)(wait) => {}
                () = self.stop.wait() => break,
            }
        }
        self.shared.ended_untold();
    }

    /// Whether a connection made at `made_at` lasted long enough to start
    /// the backoff again: Python's `_lasted`.
    fn lasted(&self, made_at: Option<f64>) -> bool {
        made_at.is_some_and(|made_at| (self.pace.monotonic)() - made_at >= LASTING_CONNECTION)
    }

    /// Sets the status, unless a stop was asked: a stopped source says no
    /// more until it ends. The stop is read once the status is locked, so
    /// that no status follows a stop's [`Shared::stopped_untold`].
    fn status(&self, status: RelayStatus, error: Option<String>) {
        let running = || !self.stop.asked();
        if let Some(set) = self.shared.set_status_while(running, status, error) {
            self.status_handed_on(status, set.0);
        }
    }

    /// Hands on the status set, and its error, where the source hands its
    /// statuses on.
    fn status_handed_on(&self, status: RelayStatus, error: Option<String>) {
        if self.setup.binding.statuses {
            drop(self.events.send(BuzzEvent::Status { status, error }));
            #[cfg(any(test, feature = "replay"))]
            self.shared.record_status_handed();
        }
    }

    /// Who may command the agent: Python's `_resolve_owner`, the owner its
    /// attestation proves, else the one the configuration names.
    fn owner(&self) -> Option<String> {
        if !self.setup.config.obey_owner_commands {
            return None;
        }
        let attested = self.agent.signer.attested_owner().map(str::to_owned);
        attested.or_else(|| self.setup.owner_pubkey.clone())
    }

    /// One connection, from its opening to its close: how it ended.
    async fn connection(&self, owner: Option<&str>, started_at: i64) -> Closed {
        let connection = match self.authenticated().await {
            Ok(connection) => connection,
            Err(code) => {
                return Closed {
                    code,
                    made_at: None,
                };
            }
        };
        self.status(RelayStatus::Connected, None);
        let made_at = Some((self.pace.monotonic)());
        if self.setup.config.auto_join {
            // A stop says its goodbye at once, as Python's stop() does
            // while the join still waits for its answer.
            tokio::select! {
                () = self.join(&connection) => {}
                () = self.stop.wait() => {
                    self.goodbye(&connection, false).await;
                    return Closed { code: None, made_at };
                }
            }
        }
        let ended = self.subscribed(&connection, owner, started_at).await;
        let close_code = connection.close_code();
        match ended {
            Ended::Stopped => self.goodbye(&connection, true).await,
            Ended::StoppedItself => {}
            Ended::Lost => connection.ended().await,
            Ended::Failed(words) => {
                self.failed(&words, close_code);
                connection.ended().await;
            }
        }
        Closed {
            code: close_code,
            made_at,
        }
    }

    /// A connection opened and authenticated: buzzkit's `connect`, raced
    /// with a stop. `Err` holds the code the relay closed with where the
    /// connection failed, `None` where a stop came first. A stop while the
    /// relay authenticates the agent says its goodbye on the connection,
    /// as Python's `stop()` publishes on the socket its `connect` still
    /// waits on, then closes it.
    async fn authenticated(&self) -> Result<Arc<Connection>, Option<u16>> {
        let opened = tokio::select! {
            opened = Connection::open(&self.agent, &self.reach) => opened,
            () = self.stop.wait() => return Err(None),
        };
        let unmade = match opened {
            Ok((connection, auth)) => {
                let authenticated = tokio::select! {
                    authenticated = connection.authenticated(auth, &self.pace) => authenticated,
                    () = self.stop.wait() => {
                        self.goodbye(&connection, false).await;
                        return Err(None);
                    }
                };
                match authenticated {
                    Ok(()) => return Ok(connection),
                    Err(unmade) => unmade,
                }
            }
            Err(unmade) => unmade,
        };
        self.failed(&unmade.words, unmade.close_code);
        Err(unmade.close_code)
    }

    /// Subscribes to the channel and reads it, the presence heartbeat
    /// beside, until the subscription ends.
    async fn subscribed(
        &self,
        connection: &Arc<Connection>,
        owner: Option<&str>,
        started_at: i64,
    ) -> Ended {
        let subscribed = connection.subscribe(&self.setup.kinds, &self.setup.relay_channel_id);
        if let Err(words) = subscribed.await {
            return Ended::Failed(words);
        }
        let presence = self.presence(connection);
        let ended = self.read(connection, owner, started_at).await;
        if let Some(presence) = presence {
            presence.ended().await;
        }
        ended
    }

    /// A connection that failed: an error, unless the relay was restarting.
    /// Its words leave out the credentials they would give away
    /// ([`failure::said`]).
    fn failed(&self, words: &str, close_code: Option<u16>) {
        let words = failure::said(words);
        if close_code == Some(GRACEFUL_RESTART) {
            self.lines.log(BuzzLog::RelayRestarting);
        } else {
            let channel = &self.setup.channel_id;
            tracing::warn!(%channel, error = %words, "Buzz source error");
            self.status(RelayStatus::Error, Some(words));
        }
    }

    /// Joins the channel as a bot, at best: Python's `_join_channel`.
    async fn join(&self, connection: &Connection) {
        let joined = match self.agent.signer.join(&self.setup.relay_channel_id) {
            Ok(event) => connection.publish(&event, &self.pace).await,
            Err(words) => Err(words),
        };
        match joined {
            Err(words) => {
                let error = str_of(words);
                self.lines.log(BuzzLog::AutoJoinFailed { error });
            }
            Ok(answer) if !answer.accepted => {
                let message = roomkit_providers_client::delivery::python_str(&answer.message);
                self.lines.log(BuzzLog::AutoJoinNotAccepted { message });
            }
            Ok(_) => {}
        }
    }

    /// The presence heartbeat, where the configuration announces it: online
    /// at once, then every 30 seconds.
    fn presence(&self, connection: &Arc<Connection>) -> Option<Heartbeat> {
        if !self.setup.config.announce_presence {
            return None;
        }
        let (connection, agent) = (Arc::clone(connection), Arc::clone(&self.agent));
        let (pace, stop, lines) = (self.pace.clone(), self.stop.clone(), self.lines.clone());
        Some(Heartbeat(tokio::spawn(async move {
            while !stop.asked() {
                let published = match agent.signer.presence("online") {
                    Ok(event) => connection.publish(&event, &pace).await.map(drop),
                    Err(words) => Err(words),
                };
                if let Err(error) = published {
                    if stop.asked() {
                        return;
                    }
                    let error = str_of(error);
                    lines.log(BuzzLog::PresenceFailed { error });
                }
                (pace.heartbeat)(PRESENCE_INTERVAL).await;
            }
        })))
    }

    /// Reads the subscription until it ends.
    async fn read(&self, connection: &Connection, owner: Option<&str>, started_at: i64) -> Ended {
        loop {
            let item = tokio::select! {
                biased;
                () = self.stop.wait() => return Ended::Stopped,
                item = connection.next() => item,
            };
            let Item::Event(event) = item else {
                return Ended::Lost;
            };
            let handled = self.handle(event, connection, owner, started_at).await;
            #[cfg(any(test, feature = "replay"))]
            self.shared.record_handled();
            match handled {
                Ok(true) => {}
                Ok(false) => return Ended::StoppedItself,
                Err(words) => return Ended::Failed(words),
            }
        }
    }

    /// What a stopped source says before it closes: its farewell; the end
    /// of its subscription, unless it stopped itself; then the close. A
    /// source asked to close only closes, as buzzkit's `close()`. A stop
    /// hurried ends its farewell at its first wait, as Python's cut stop
    /// ends its goodbye at its first await: the offline sent, its answer
    /// not awaited, no leave.
    pub(super) async fn goodbye(&self, connection: &Connection, unsubscribe: bool) {
        if self.stop.closes_only() {
            connection.close().await;
            return;
        }
        tokio::select! {
            biased;
            () = self.farewell(connection) => {}
            () = self.stop.hurried() => {}
        }
        if unsubscribe {
            connection.unsubscribe().await;
        }
        connection.close().await;
        tracing::info!(channel = %self.setup.channel_id, "Buzz source stopped");
    }

    /// Offline, where the source announces its presence; its leave, where
    /// it leaves on stop; each answer awaited.
    async fn farewell(&self, connection: &Connection) {
        let config = &self.setup.config;
        if config.announce_presence
            && let Ok(event) = self.agent.signer.presence("offline")
        {
            drop(connection.publish(&event, &self.pace).await);
        }
        if config.leave_on_stop
            && let Ok(event) = self.agent.signer.leave(&self.setup.relay_channel_id)
        {
            drop(connection.publish(&event, &self.pace).await);
        }
    }

    /// The end of a source whose relay closed with 1008: the community is
    /// deleted, and connecting again would be refused for ever.
    fn end_for_deleted_community(&self) {
        let channel = &self.setup.channel_id;
        tracing::error!(%channel, "the relay closed with 1008, the community is deleted; not reconnecting");
        let error = self.shared.set_status(
            RelayStatus::Error,
            Some("community deleted (close 1008)".to_owned()),
        );
        self.status_handed_on(RelayStatus::Error, error);
    }
}
