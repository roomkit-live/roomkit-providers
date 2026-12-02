//! The gateway: Python's `DiscordGatewaySource`, on `twilight-gateway`.
//!
//! twilight holds the connection: it identifies, beats, resumes and
//! connects again. The gateway reads each dispatch it receives as
//! discord.py reads it: READY and the guild, channel and thread events
//! keep what the bot looks a channel up in; a message and a reaction are
//! handed on.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use futures_util::StreamExt as _;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ChannelId, InboundMessage};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use twilight_gateway::{CloseFrame, ConfigBuilder, Message, MessageSender, Shard, ShardId};
use twilight_model::gateway::payload::outgoing::identify::IdentifyProperties;

use crate::DiscordConfig;
use crate::json::member;
use crate::message::{DiscordReaction, ReactionAction, Reader, reaction};
use crate::rest::PROVIDER;
use crate::state::{GatewayStatus, Shared};

/// How long the gateway waits for a guild READY announced, from READY or
/// the last guild that arrived: discord.py's `guild_ready_timeout`.
const GUILD_READY_TIMEOUT: Duration = Duration::from_secs(2);

/// The members of a guild Discord sends at most in `GUILD_CREATE`:
/// discord.py's.
const LARGE_THRESHOLD: u64 = 250;

/// The name the gateway identifies its client by.
const CLIENT_NAME: &str = "roomkit-providers";

/// How long a stop waits for Discord to answer the close.
const CLOSE_PATIENCE: Duration = Duration::from_secs(5);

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
    Reaction(DiscordReaction),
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
}

/// A started gateway's connection.
#[derive(Debug)]
struct Running {
    sender: MessageSender,
    stopping: Arc<AtomicBool>,
    task: JoinHandle<()>,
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
        };
        Self {
            config,
            reader,
            shared: Arc::new(Shared::new()),
            running: Mutex::new(None),
            url: None,
        }
    }

    /// Connects to `url` instead of Discord's gateway: a test's fake.
    #[cfg(test)]
    pub(crate) fn connect_to(&mut self, url: String) {
        self.url = Some(url);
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
    /// The gateway is connected once every guild READY announced arrived,
    /// or none came for 2 seconds.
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
        let stopping = Arc::new(AtomicBool::new(false));
        self.shared.set_status(GatewayStatus::Connecting);
        let sender = shard.sender();
        let connection = Connection {
            shard,
            shared: Arc::clone(&self.shared),
            reader: self.reader.clone(),
            events,
            stopping: Arc::clone(&stopping),
            guilds_due: None,
        };
        *running = Some(Running {
            sender,
            stopping,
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

    /// Closes the connection to the gateway: Python's `stop()`.
    pub async fn stop(&self) {
        let running = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut running) = running {
            running.stopping.store(true, Ordering::SeqCst);
            running.sender.close(CloseFrame::NORMAL).ok();
            if tokio::time::timeout(CLOSE_PATIENCE, &mut running.task)
                .await
                .is_err()
            {
                running.task.abort();
            }
        }
        self.shared.set_status(GatewayStatus::Stopped);
    }
}

impl Drop for DiscordGateway {
    fn drop(&mut self) {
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
        drop(rustls::crypto::ring::default_provider().install_default());
    }
}

/// A started gateway's connection, read in a task of its own.
struct Connection {
    shard: Shard,
    shared: Arc<Shared>,
    reader: Reader,
    events: mpsc::UnboundedSender<DiscordEvent>,
    stopping: Arc<AtomicBool>,
    /// When the guilds READY announced are waited for no longer.
    guilds_due: Option<Instant>,
}

impl Connection {
    async fn run(mut self) {
        let mut closed_with = None;
        loop {
            let due = self.guilds_due;
            let received = tokio::select! {
                received = self.shard.next() => received,
                () = sleep_until(due), if due.is_some() => {
                    self.guilds_due = None;
                    self.shared.set_status(GatewayStatus::Connected);
                    continue;
                }
            };
            match received {
                Some(Ok(Message::Text(text))) => self.dispatched(&text),
                Some(Ok(Message::Close(frame))) => {
                    if self.stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    closed_with = frame.map(|frame| (frame.code, frame.reason.into_owned()));
                }
                Some(Err(error)) => tracing::warn!(%error, "the Discord gateway failed"),
                None => {
                    // twilight connects no more: Discord closed for good.
                    let (code, reason) = closed_with.unwrap_or_default();
                    tracing::error!(code, %reason, "the Discord gateway closed the connection");
                    self.shared.set_status(GatewayStatus::Error);
                    break;
                }
            }
        }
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
                let none_due = cache.ready(data);
                drop(cache);
                self.guilds_awaited(none_due);
                None
            }
            "GUILD_CREATE" => {
                let awaited = cache.guild_created(data);
                let none_due = !cache.waiting();
                drop(cache);
                if awaited {
                    self.guilds_awaited(none_due);
                }
                None
            }
            "GUILD_DELETE" => {
                cache.guild_deleted(data);
                None
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
                cache.channel_set(data);
                None
            }
            "THREAD_CREATE" | "THREAD_UPDATE" => {
                cache.thread_set(data);
                None
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                cache.channel_deleted(data);
                None
            }
            "THREAD_LIST_SYNC" => {
                cache.threads_synced(data);
                None
            }
            "MESSAGE_CREATE" => self.reader.message(data, &cache).map(DiscordEvent::Message),
            "MESSAGE_REACTION_ADD" => {
                Some(DiscordEvent::Reaction(reaction(ReactionAction::Add, data)))
            }
            "MESSAGE_REACTION_REMOVE" => Some(DiscordEvent::Reaction(reaction(
                ReactionAction::Remove,
                data,
            ))),
            _ => None,
        };
        if let Some(event) = handed {
            // A host that dropped the events reads none of them.
            if self.events.send(event).is_err() {
                tracing::trace!("a Discord event no one reads");
            }
        }
    }

    /// READY came, or a guild it announced: connected where no guild is
    /// due any more, else once none came for a while.
    fn guilds_awaited(&mut self, none_due: bool) {
        if none_due {
            self.guilds_due = None;
            self.shared.set_status(GatewayStatus::Connected);
        } else {
            self.guilds_due = Some(Instant::now() + GUILD_READY_TIMEOUT);
        }
    }
}

/// Returns at `due`; never where it is `None`.
async fn sleep_until(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}
