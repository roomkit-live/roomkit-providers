//! Facebook's Messenger part: its configuration, how its provider is
//! built, its webhook reader, and the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_messenger::{MessengerConfig, parse_messenger_webhook};

use crate::messenger_vendor::MessengerVendor;
use crate::sms_vendor::Keys;

/// Facebook's Messenger provider.
#[derive(Debug)]
pub(crate) struct FacebookMessenger;

impl MessengerVendor for FacebookMessenger {
    type Config = MessengerConfig;
    type Provider = roomkit_providers_messenger::FacebookMessenger;

    const NAME: &'static str = "facebook";
    const RECORDED_AS: &'static str = "FacebookMessengerProvider";
    const LABEL: &'static str = "messenger";

    fn keyed(mut config: MessengerConfig, keys: &Keys) -> MessengerConfig {
        config.page_access_token = keys
            .get("page_access_token")
            .cloned()
            .flatten()
            .unwrap_or_default();
        config.app_secret = keys.get("app_secret").cloned().flatten();
        config
    }

    fn built(config: MessengerConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Vec<InboundMessage>, ChannelError> {
        parse_messenger_webhook(payload, channel_id).map_err(ChannelError::from)
    }
}
