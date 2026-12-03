//! Discord's bot part: its configuration, how its gateway and its bot are
//! built and driven, how a message is read, and the names `RoomKit` knows
//! it by.

use std::net::SocketAddr;
use std::time::Duration;

use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, MediaContent, RoomEvent};
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_client::items::{Yielder, items};
use roomkit_providers_discord::{
    DiscordConfig, DiscordEvent, DiscordGateway, DiscordMessage, GatewayStatus,
    parse_discord_message,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::discord_vendor::{DiscordVendor, Events, Waiting, Warned};
use crate::sms_vendor::Keys;

/// The type `RoomKit`'s parser gives an attachment that names none.
const UNTYPED: &str = "application/octet-stream";

/// Discord's bot and its gateway.
#[derive(Debug)]
pub(crate) struct DiscordBot;

/// The configuration in the JSON form of its Python model: its token
/// masked, which crosses apart.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Form {
    #[serde(default)]
    bot_token: String,
    intents_message_content: bool,
    ignore_bots: bool,
}

/// Discord's gateway as the package holds it. It hands every message
/// unparsed, each read here: by the host's own parser where it has one,
/// else as `RoomKit`'s `parse_discord_message` reads it, and a message that
/// parser raises of named, for the package to log as `RoomKit`'s source
/// does; and each line `RoomKit`'s source logs, for the package to log in
/// its words.
pub(crate) struct Held {
    gateway: DiscordGateway,
    config: DiscordConfig,
    reading: Reading,
}

/// How the package reads the messages of a gateway.
#[derive(Clone)]
struct Reading {
    channel_id: ChannelId,
    ignore_bots: bool,
    own_parser: bool,
}

impl Held {
    /// The gateway `config` configures, its messages read as `reading`
    /// says.
    fn of(config: DiscordConfig, reading: Reading) -> Self {
        let gateway = DiscordGateway::new(config.clone(), reading.channel_id.clone());
        Self {
            gateway: gateway.with_own_parser().with_logs(),
            config,
            reading,
        }
    }
}

impl Reading {
    /// An event of the gateway, in the JSON form the package reads; `None`
    /// for one it does not know, and for a message left out.
    fn form_of(&self, event: DiscordEvent) -> Option<Value> {
        let form = match event {
            DiscordEvent::Message(message) => json!({"kind": "message", "message": message}),
            DiscordEvent::Reaction(reaction) => {
                json!({"kind": "reaction", "reaction": reaction})
            }
            DiscordEvent::Logged(line) => json!({"kind": "logged", "line": line}),
            DiscordEvent::Unparsed {
                message,
                bot_user_id,
            } if self.own_parser => {
                json!({"kind": "unparsed", "message": message, "bot_user_id": bot_user_id})
            }
            DiscordEvent::Unparsed {
                message,
                bot_user_id,
            } => return self.read(&message, bot_user_id.as_deref()),
            _ => return None,
        };
        Some(form)
    }

    /// `message` as `RoomKit`'s default parser reads it; where that parser
    /// raises of the message's first attachment, the message, which the
    /// package builds the attachment of as that parser builds it, and why
    /// this crate's model refuses it.
    fn read(&self, message: &DiscordMessage, bot_user_id: Option<&str>) -> Option<Value> {
        let channel_id = &self.channel_id;
        let ignore_bots = self.ignore_bots;
        if let Some(read) = parse_discord_message(message, channel_id, bot_user_id, ignore_bots) {
            return Some(json!({"kind": "message", "message": read}));
        }
        let author = &message.author;
        let own = bot_user_id.is_some() && author.id.as_deref() == bot_user_id;
        if own || (ignore_bots && author.bot) {
            return None;
        }
        let reason = refusal(message)?;
        Some(json!({"kind": "refused", "message": message, "reason": reason}))
    }
}

/// Why `RoomKit`'s model refuses `message`'s first attachment, which its
/// parser makes the message's media of: its parser raises there, where
/// this crate's leaves the message out.
fn refusal(message: &DiscordMessage) -> Option<String> {
    let first = message.attachments.first();
    let first = first.filter(|first| !first.url.is_empty())?;
    let mime = first
        .content_type
        .as_deref()
        .filter(|mime| !mime.is_empty());
    let media = MediaContent::new(&first.url, mime.unwrap_or(UNTYPED));
    media.err().map(|refused| refused.to_string())
}

impl DiscordVendor for DiscordBot {
    type Config = Form;
    type Gateway = Held;
    type Provider = roomkit_providers_discord::DiscordBot;

    const NAME: &'static str = "bot";
    const RECORDED_AS: &'static str = "discord";
    const LABEL: &'static str = "discord";

    fn keyed(mut config: Form, keys: &Keys) -> Form {
        config.bot_token = keys.get("bot_token").cloned().flatten().unwrap_or_default();
        config
    }

    fn gateway(config: Form, channel_id: ChannelId, own_parser: bool) -> Held {
        let reading = Reading {
            channel_id,
            ignore_bots: config.ignore_bots,
            own_parser,
        };
        let config = DiscordConfig {
            intents_message_content: config.intents_message_content,
            ignore_bots: config.ignore_bots,
            ..DiscordConfig::new(config.bot_token)
        };
        Held::of(config, reading)
    }

    fn bot(gateway: &Held) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(&gateway.gateway)
    }

    fn replaying(
        gateway: &Held,
        gateway_url: &str,
        guild_ready: Duration,
        fake: SocketAddr,
        clock: f64,
        read: Duration,
    ) -> Result<(Held, Self::Provider, ReplayWaits), ProviderError> {
        let mut held = Held::of(gateway.config.clone(), gateway.reading.clone());
        held.gateway = held
            .gateway
            .replaying(gateway_url)?
            .with_guild_ready_timeout(guild_ready);
        let (bot, waits) = Self::Provider::replaying(&held.gateway, fake, clock, read)?;
        Ok((held, bot, waits))
    }

    fn name(gateway: &Held) -> String {
        gateway.gateway.name()
    }

    fn status(gateway: &Held) -> &'static str {
        match gateway.gateway.status() {
            GatewayStatus::Connecting => "connecting",
            GatewayStatus::Connected => "connected",
            GatewayStatus::Error => "error",
            GatewayStatus::Stopped | _ => "stopped",
        }
    }

    fn error(gateway: &Held) -> Option<String> {
        gateway.gateway.error()
    }

    fn start(gateway: &Held) -> Result<Events, ProviderError> {
        let mut events = gateway.gateway.start()?;
        let reading = gateway.reading.clone();
        Ok(Box::pin(items(move |out: Yielder<Value>| async move {
            while let Some(event) = events.recv().await {
                if let Some(form) = reading.form_of(event) {
                    out.give(form).await;
                }
            }
        })))
    }

    fn stop(gateway: &Held) -> Waiting<'_, ()> {
        Box::pin(gateway.gateway.stop())
    }

    fn connected(gateway: &Held) -> Waiting<'_, bool> {
        Box::pin(gateway.gateway.wait_until_connected())
    }

    fn send<'a>(
        bot: &'a Self::Provider,
        event: &'a RoomEvent,
        to: &'a str,
    ) -> Waiting<'a, Result<Warned, ChannelError>> {
        Box::pin(bot.send_warned(event, to))
    }

    fn read(
        message: &Value,
        channel_id: &ChannelId,
        bot_user_id: Option<&str>,
        ignore_bots: bool,
    ) -> Result<Option<InboundMessage>, ChannelError> {
        let message: DiscordMessage = serde_json::from_value(message.clone()).map_err(|error| {
            ChannelError::from(RoomKitError::Value(format!(
                "the message does not read: {error}"
            )))
        })?;
        // The reference crosses as Python's `str(ref_id) if ref_id else
        // None` reads the object's own: a text of zeros answers its message
        // there, where a gateway's id of 0, an integer to discord.py, does
        // not. It is taken as it crosses.
        let reference = message.reference.as_ref();
        let answered = reference.and_then(|reference| reference.message_id.clone());
        let read = parse_discord_message(&message, channel_id, bot_user_id, ignore_bots);
        Ok(read.map(|mut read| {
            read.thread_id = answered.filter(|id| !id.is_empty());
            read
        }))
    }
}
