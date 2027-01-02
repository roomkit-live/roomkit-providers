//! The gateway: Python's `DiscordGatewaySource`, on `twilight-gateway`.
//!
//! twilight holds the connection: it identifies, beats, resumes and
//! connects again. The gateway reads each dispatch it receives as
//! discord.py reads it: READY and the guild, channel and thread events
//! keep what the bot looks a channel up in; a message and a reaction are
//! handed on.

use std::future::{Future as _, poll_fn};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use futures_util::StreamExt as _;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ChannelId, InboundMessage};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use twilight_gateway::{CloseFrame, ConfigBuilder, Message, Shard, ShardId, ShardState};
use twilight_model::gateway::payload::outgoing::identify::IdentifyProperties;

use crate::DiscordConfig;
use crate::json::member;
use crate::message::{DiscordMessage, DiscordReaction, ReactionAction, Reader, handed_reaction};
use crate::rest::PROVIDER;
use crate::state::{GatewayStatus, Shared};

/// How long the gateway waits for one more guild, after READY or after the
/// last guild that arrived, before it is ready: discord.py's
/// `guild_ready_timeout`.
const GUILD_READY_TIMEOUT: Duration = Duration::from_secs(2);

/// The wait for one more guild of the tests whose fake sends READY and its
/// guilds in one write: the connection reads them all before it looks at
/// its timer, so a short wait loses none of them.
#[cfg(test)]
pub(crate) const BURST_READY_WAIT: Duration = Duration::from_millis(10);

/// The members of a guild Discord sends at most in `GUILD_CREATE`:
/// discord.py's.
const LARGE_THRESHOLD: u64 = 250;

/// The name the gateway identifies its client by.
const CLIENT_NAME: &str = "roomkit-providers";

/// The close a stop sends on a connection open: RoomKit's, discord.py's
/// reader closing with code 4000 once aiohttp's close breaks it off, its
/// reason empty. Not 1000: Discord keeps the session resumable.
const STOP_CLOSE: CloseFrame<'static> = CloseFrame::new(4000, "");

/// What the gateway hands on: a message, or a reaction.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "a message is what the gateway hands on most: boxed, each would cost an allocation \
              more to save the room of the few reactions"
)]
#[non_exhaustive]
pub enum DiscordEvent {
    /// A message, as Python's `parse_discord_message` reads it: what a
    /// source emits for the kit to process.
    Message(InboundMessage),
    /// A reaction added or removed: what Python's source hands `on_event`.
    /// The bot's own are dropped.
    Reaction(DiscordReaction),
    /// A message handed unparsed, by a gateway that hands its messages to a
    /// host's own parser ([`DiscordGateway::with_own_parser`]): what
    /// Python's source hands its `parser`, every message the gateway reads,
    /// the bot's own among them.
    Unparsed {
        /// The message, as discord.py makes it.
        message: DiscordMessage,
        /// The bot's own user, as READY names it: Python's `bot_user_id`.
        bot_user_id: Option<String>,
    },
    /// A line Python's source logs, in its order among the events: what a
    /// binding logs in Python's words. Handed only by a gateway built
    /// [`with_logs`](DiscordGateway::with_logs).
    #[doc(hidden)]
    Logged(DiscordLog),
}

/// A line Python's source logs, with what its words name: handed on
/// ([`DiscordEvent::Logged`]) by a gateway built
/// [`with_logs`](DiscordGateway::with_logs), in its order among the events.
/// The words are the binding's to write: the gateway traces each line in
/// its own.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "name", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiscordLog {
    /// The gateway is ready, no guild having arrived for 2 seconds after
    /// READY or after the last one: Python's `on_ready`, after each READY.
    Ready {
        /// The bot's own user, as discord.py's `str()` writes it.
        user: String,
        /// The names of the guilds known, in discord.py's order: READY's,
        /// then each new one as it arrived; `""` for one that has not.
        guilds: Vec<String>,
    },
}

/// The events of a started gateway, in the order Discord sent them: a
/// stream, which ends once the gateway stops.
#[derive(Debug)]
pub struct DiscordEvents {
    received: mpsc::UnboundedReceiver<DiscordEvent>,
}

impl DiscordEvents {
    /// The next event; `None` once the gateway stopped.
    pub async fn recv(&mut self) -> Option<DiscordEvent> {
        self.received.recv().await
    }

    /// The next event already received, if any.
    pub fn try_recv(&mut self) -> Option<DiscordEvent> {
        self.received.try_recv().ok()
    }
}

impl Stream for DiscordEvents {
    type Item = DiscordEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<DiscordEvent>> {
        self.received.poll_recv(cx)
    }
}

/// The connection of a bot to Discord's gateway: Python's
/// `DiscordGatewaySource`. A [`DiscordBot`](crate::DiscordBot) built over
/// it sends while it is connected, and looks channels up among those it
/// made known.
///
/// ```no_run
/// use roomkit_core::model::ChannelId;
/// use roomkit_providers_discord::{DiscordConfig, DiscordEvent, DiscordGateway};
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let config = DiscordConfig::new(std::env::var("DISCORD_BOT_TOKEN")?);
/// let gateway = DiscordGateway::new(config, ChannelId::new("discord")?);
/// let mut events = gateway.start()?;
/// while let Some(event) = events.recv().await {
///     if let DiscordEvent::Message(message) = event {
///         println!("{}: {:?}", message.sender_id, message.content);
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct DiscordGateway {
    config: DiscordConfig,
    reader: Reader,
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
    /// Where it connects: Discord's gateway where `None`.
    url: Option<String>,
    /// Whether it hands on the lines Python's source logs.
    logs: bool,
    /// How long it waits for one more guild before it is ready.
    guild_ready_timeout: Duration,
}

/// A started gateway's connection. Dropped, it ends the connection: a stop
/// cut leaves none behind.
#[derive(Debug)]
struct Running {
    /// Asks the connection to stop.
    stop: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl DiscordGateway {
    /// The gateway of the bot `config` names, whose messages arrive on the
    /// channel `channel_id` (Python's `channel_id`, `"discord"` by
    /// default). It connects once started.
    #[must_use]
    pub fn new(config: DiscordConfig, channel_id: ChannelId) -> Self {
        let reader = Reader {
            channel_id,
            ignore_bots: config.ignore_bots,
            own_parser: false,
        };
        Self {
            config,
            reader,
            shared: Arc::new(Shared::new()),
            running: Mutex::new(None),
            url: None,
            logs: false,
            guild_ready_timeout: GUILD_READY_TIMEOUT,
        }
    }

    /// The gateway handing each message it reads unparsed
    /// ([`DiscordEvent::Unparsed`]), for the host's own parser to read:
    /// Python's `parser`. A host reads the default way of one with
    /// [`parse_discord_message`](crate::parse_discord_message).
    #[must_use]
    pub fn with_own_parser(mut self) -> Self {
        self.reader.own_parser = true;
        self
    }

    /// The gateway handing on each line Python's source logs
    /// ([`DiscordEvent::Logged`]), in its order among the events: what a
    /// binding logs in Python's words. The gateway traces each line all
    /// the same.
    #[doc(hidden)]
    #[must_use]
    pub fn with_logs(mut self) -> Self {
        self.logs = true;
        self
    }

    /// Connects to `url` instead of Discord's gateway: a test's fake.
    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn connect_to(&mut self, url: String) {
        self.url = Some(url);
    }

    /// The gateway waiting `wait` for one more guild before it is ready, in
    /// place of discord.py's 2 seconds: for the tests of a replay, whose
    /// fake sends READY and its guilds at once, never for a host.
    #[cfg(any(test, feature = "replay"))]
    #[doc(hidden)]
    #[must_use]
    pub fn with_guild_ready_timeout(mut self, wait: Duration) -> Self {
        self.guild_ready_timeout = wait;
        self
    }

    /// The gateway as a replay of recorded cases drives it, outside this
    /// crate's tests: it connects to `url`, a local fake of Discord's
    /// gateway, over plain WebSocket.
    ///
    /// # Errors
    ///
    /// A `url` that names no loopback address: a replay connects nowhere
    /// off the machine.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(mut self, url: &str) -> Result<Self, ProviderError> {
        let read = reqwest::Url::parse(url).ok();
        let address = read.as_ref().and_then(reqwest::Url::host_str);
        let address = address.map(|host| host.trim_start_matches('[').trim_end_matches(']'));
        let address = address.and_then(|host| host.parse::<std::net::IpAddr>().ok());
        let over_ws = read.is_some_and(|url| url.scheme() == "ws");
        if !(over_ws && address.is_some_and(|address| address.is_loopback())) {
            return Err(refused(
                "a replay connects to a loopback address only, over ws",
            ));
        }
        self.connect_to(url.to_owned());
        Ok(self)
    }

    /// The source's name: Python's `discord:<channel_id>`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("discord:{}", self.reader.channel_id)
    }

    /// Where the gateway stands.
    #[must_use]
    pub fn status(&self) -> GatewayStatus {
        self.shared.status()
    }

    /// Why the gateway stands in [`GatewayStatus::Error`]: the code and the
    /// reason Discord closed its last connection for good with. `None`
    /// where no connection ended so since the gateway was last started, and
    /// where it was stopped before its connection ended.
    #[must_use]
    pub fn error(&self) -> Option<String> {
        self.shared.error()
    }

    pub(crate) const fn config(&self) -> &DiscordConfig {
        &self.config
    }

    pub(crate) fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// Returns once the gateway is connected, `true`, or stands where it
    /// will not be without a new start, `false`: stopped, or refused for
    /// good.
    pub async fn wait_until_connected(&self) -> bool {
        self.shared.settled().await
    }

    /// Connects to Discord's gateway as the bot, with discord.py's default
    /// intents and the message content where the configuration asks for it:
    /// the events Discord sends from then on, until [`stop`](Self::stop).
    /// The gateway is connected once no guild arrived for 2 seconds after
    /// READY, or after the last guild that arrived meanwhile, as
    /// discord.py's client is ready.
    ///
    /// # Errors
    ///
    /// A gateway started already, or started outside a Tokio runtime.
    pub fn start(&self) -> Result<DiscordEvents, ProviderError> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if running
            .as_ref()
            .is_some_and(|running| !running.task.is_finished())
        {
            return Err(refused("the gateway is started already"));
        }
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| refused("the gateway starts within a Tokio runtime"))?;
        let shard = self.shard();
        let (events, received) = mpsc::unbounded_channel();
        let stop = Arc::new(Notify::new());
        self.shared.started();
        let connection = Connection {
            shard,
            shared: Arc::clone(&self.shared),
            reader: self.reader.clone(),
            events,
            stop: Arc::clone(&stop),
            guilds_due: None,
            guild_ready_timeout: self.guild_ready_timeout,
            logs: self.logs,
        };
        *running = Some(Running {
            stop,
            task: runtime.spawn(connection.run()),
        });
        Ok(DiscordEvents { received })
    }

    /// The shard of the bot, as discord.py identifies.
    fn shard(&self) -> Shard {
        ensure_tls_provider();
        let properties = IdentifyProperties::new(CLIENT_NAME, CLIENT_NAME, std::env::consts::OS);
        let mut config = ConfigBuilder::new(self.config.bot_token.clone(), self.config.intents())
            .identify_properties(properties)
            .large_threshold(LARGE_THRESHOLD);
        if let Some(url) = &self.url {
            config = config.proxy_url(url.clone());
        }
        Shard::with_config(ShardId::ONE, config.build())
    }

    /// Closes the connection to the gateway, at once, as Python's `stop()`
    /// does (discord.py's close on aiohttp, its reader waiting): on a
    /// connection open, a close of code 4000 is sent, and the connection
    /// ended without waiting for Discord to answer. No frame read once it
    /// is asked is handed on, the gateway is not ready after it, and a stop
    /// cut ends the connection all the same.
    pub async fn stop(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut running) = running {
            running.stop.notify_one();
            // The connection ends at once, as it takes the stop; a task
            // that failed has ended too.
            drop((&mut running.task).await);
        }
        self.shared.set_status(GatewayStatus::Stopped);
    }
}

impl Drop for DiscordGateway {
    /// Stops the gateway as [`stop`](DiscordGateway::stop) does, without
    /// waiting for Discord: the bots built over it send no more.
    fn drop(&mut self) {
        self.shared.set_status(GatewayStatus::Stopped);
        let running = self
            .running
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = running.take() {
            running.task.abort();
        }
    }
}

/// The error of a gateway that cannot start.
fn refused(said: &str) -> ProviderError {
    let options = ProviderErrorOptions {
        provider: PROVIDER.to_owned(),
        before_request: true,
        ..ProviderErrorOptions::default()
    };
    ProviderError::new(said, options)
}

/// Gives rustls the ring provider where none is the process's, so that the
/// gateway's TLS can be made: twilight builds its own, with the process's.
fn ensure_tls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Another thread may have given one meanwhile: either stands.
        #[expect(
            deprecated,
            reason = "no post-quantum key exchange in ring; the providers keep one TLS stack"
        )]
        let ring = rustls::crypto::ring::default_provider();
        drop(ring.install_default());
    }
}

/// A started gateway's connection, read in a task of its own.
struct Connection {
    shard: Shard,
    shared: Arc<Shared>,
    reader: Reader,
    events: mpsc::UnboundedSender<DiscordEvent>,
    /// Asks the connection to stop: once, by the gateway's stop.
    stop: Arc<Notify>,
    /// When the gateway waits for guilds no longer, while it waits.
    guilds_due: Option<Instant>,
    /// How long it waits for one more guild.
    guild_ready_timeout: Duration,
    /// Whether the lines Python's source logs are handed on.
    logs: bool,
}

impl Connection {
    async fn run(mut self) {
        let mut closed_with = None;
        loop {
            let due = self.guilds_due;
            let received = tokio::select! {
                // A stop asked is taken before any frame read after it, and
                // before the end of a wait for guilds: the connection ends
                // there, the shard dropped with its socket.
                biased;
                () = self.stop.notified() => {
                    self.closed().await;
                    break;
                }
                received = self.shard.next() => received,
                () = sleep_until(due), if due.is_some() => {
                    self.ready();
                    continue;
                }
            };
            match received {
                Some(Ok(Message::Text(text))) => self.dispatched(&text),
                Some(Ok(Message::Close(frame))) => {
                    closed_with = frame.map(|frame| (frame.code, frame.reason.into_owned()));
                }
                Some(Err(error)) => tracing::warn!(%error, "the Discord gateway failed"),
                None => {
                    // twilight connects no more: Discord closed for good.
                    let (code, reason) = closed_with.unwrap_or_default();
                    tracing::error!(code, %reason, "the Discord gateway closed the connection");
                    let said = format!("Discord closed the gateway's connection: {code} {reason}");
                    self.shared.failed(said.trim_end().to_owned());
                    break;
                }
            }
        }
    }

    /// A stop's close, on a connection open: `STOP_CLOSE`, written by one
    /// poll of the shard, which sends what it holds before it reads; what
    /// that poll reads is dropped. Discord's answer is not waited for:
    /// discord.py's close does not wait for it while its reader waits, as
    /// it does throughout a connection. A close the socket cannot take at
    /// once is not sent: the connection dropped keeps the session
    /// resumable all the same.
    async fn closed(&mut self) {
        if !self.open() {
            return;
        }
        self.shard.close(STOP_CLOSE);
        let mut next = self.shard.next();
        poll_fn(|cx| {
            drop(Pin::new(&mut next).poll(cx));
            Poll::Ready(())
        })
        .await;
    }

    /// Whether the shard has a connection open to send a close on: it is
    /// identifying or identified. Disconnected, it is connecting, waiting
    /// to connect again, or closing a connection: twilight would hold the
    /// close until it connected again.
    const fn open(&self) -> bool {
        matches!(
            self.shard.state(),
            ShardState::Identifying | ShardState::Active | ShardState::Resuming
        )
    }

    /// Reads a frame the gateway sent.
    fn dispatched(&mut self, text: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let (Some(0), Some(event)) = (member(&frame, "op").as_u64(), member(&frame, "t").as_str())
        else {
            return;
        };
        let data = member(&frame, "d");
        let mut cache = self.shared.cache();
        let handed = match event {
            "READY" => {
                cache.ready(data);
                drop(cache);
                self.guilds_awaited();
                None
            }
            "GUILD_CREATE" => {
                let arrived = cache.guild_created(data);
                drop(cache);
                if arrived && self.guilds_due.is_some() {
                    self.guilds_awaited();
                }
                None
            }
            "MESSAGE_CREATE" => self.reader.handed(data, &cache),
            "MESSAGE_REACTION_ADD" => handed_reaction(ReactionAction::Add, data, &cache),
            "MESSAGE_REACTION_REMOVE" => handed_reaction(ReactionAction::Remove, data, &cache),
            _ => {
                cache.changed(event, data);
                None
            }
        };
        if let Some(event) = handed {
            // A host that dropped the events reads none of them.
            if self.events.send(event).is_err() {
                tracing::trace!("a Discord event no one reads");
            }
        }
    }

    /// READY came, or a guild arrived while the gateway waits for its
    /// guilds: it is ready once no other arrives for `guild_ready_timeout`,
    /// as discord.py's `_delay_ready` waits. A guild arriving unavailable
    /// is none, as discord.py puts none on hold; no guild is chunked, the
    /// gateway asking for no member, as discord.py's client of RoomKit's
    /// intents asks none.
    fn guilds_awaited(&mut self) {
        self.guilds_due = Some(Instant::now() + self.guild_ready_timeout);
    }

    /// The gateway waits for guilds no longer: the line
    /// Python's source logs of it, on each READY, traced, and handed on
    /// where the binding logs it; then the gateway is connected.
    fn ready(&mut self) {
        self.guilds_due = None;
        let line = self.shared.cache().ready_line();
        let DiscordLog::Ready { user, guilds } = &line;
        tracing::info!(user, guilds = guilds.len(), "Discord gateway ready");
        if self.logs && self.events.send(DiscordEvent::Logged(line)).is_err() {
            tracing::trace!("a Discord line no one reads");
        }
        self.shared.advance(GatewayStatus::Connected);
    }
}

/// Returns at `due`; never where it is `None`.
async fn sleep_until(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod ready_tests;
#[cfg(test)]
mod stop_tests;
