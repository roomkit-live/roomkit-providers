//! Discord's bot part: its configuration, how its gateway and its bot are
//! built and driven, how a message is read, and the names `RoomKit` knows
//! it by.

use std::net::SocketAddr;
use std::time::Duration;

use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage};
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_client::items::{Yielder, items};
use roomkit_providers_discord::{
    DiscordConfig, DiscordEvent, DiscordGateway, DiscordMessage, GatewayStatus,
    parse_discord_message,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::discord_vendor::{DiscordVendor, Events, Waiting};
use crate::sms_vendor::Keys;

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

/// An event of the gateway, in the JSON form the package reads; `None` for
/// one it does not know.
fn form_of(event: DiscordEvent) -> Option<Value> {
    let form = match event {
        DiscordEvent::Message(message) => json!({"kind": "message", "message": message}),
        DiscordEvent::Reaction(reaction) => json!({"kind": "reaction", "reaction": reaction}),
        DiscordEvent::Unparsed {
            message,
            bot_user_id,
        } => json!({"kind": "unparsed", "message": message, "bot_user_id": bot_user_id}),
        _ => return None,
    };
    Some(form)
}

impl DiscordVendor for DiscordBot {
    type Config = Form;
    type Gateway = DiscordGateway;
    type Provider = roomkit_providers_discord::DiscordBot;

    const NAME: &'static str = "bot";
    const RECORDED_AS: &'static str = "discord";
    const LABEL: &'static str = "discord";

    fn keyed(mut config: Form, keys: &Keys) -> Form {
        config.bot_token = keys.get("bot_token").cloned().flatten().unwrap_or_default();
        config
    }

    fn gateway(config: Form, channel_id: ChannelId, own_parser: bool) -> DiscordGateway {
        let config = DiscordConfig {
            intents_message_content: config.intents_message_content,
            ignore_bots: config.ignore_bots,
            ..DiscordConfig::new(config.bot_token)
        };
        let gateway = DiscordGateway::new(config, channel_id);
        if own_parser {
            gateway.with_own_parser()
        } else {
            gateway
        }
    }

    fn bot(gateway: &DiscordGateway) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(gateway)
    }

    fn replaying(
        gateway: DiscordGateway,
        gateway_url: &str,
        fake: SocketAddr,
        clock: f64,
        read: Duration,
    ) -> Result<(DiscordGateway, Self::Provider, ReplayWaits), ProviderError> {
        let gateway = gateway.replaying(gateway_url)?;
        let (bot, waits) = Self::Provider::replaying(&gateway, fake, clock, read)?;
        Ok((gateway, bot, waits))
    }

    fn name(gateway: &DiscordGateway) -> String {
        gateway.name()
    }

    fn status(gateway: &DiscordGateway) -> &'static str {
        match gateway.status() {
            GatewayStatus::Connecting => "connecting",
            GatewayStatus::Connected => "connected",
            GatewayStatus::Error => "error",
            GatewayStatus::Stopped | _ => "stopped",
        }
    }

    fn error(gateway: &DiscordGateway) -> Option<String> {
        gateway.error()
    }

    fn start(gateway: &DiscordGateway) -> Result<Events, ProviderError> {
        let mut events = gateway.start()?;
        Ok(Box::pin(items(move |out: Yielder<Value>| async move {
            while let Some(event) = events.recv().await {
                if let Some(form) = form_of(event) {
                    out.give(form).await;
                }
            }
        })))
    }

    fn stop(gateway: &DiscordGateway) -> Waiting<'_, ()> {
        Box::pin(gateway.stop())
    }

    fn connected(gateway: &DiscordGateway) -> Waiting<'_, bool> {
        Box::pin(gateway.wait_until_connected())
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
        Ok(parse_discord_message(
            &message,
            channel_id,
            bot_user_id,
            ignore_bots,
        ))
    }
}
