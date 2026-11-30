//! Sinch's SMS part: its configuration, how its provider is built, its
//! webhook readers, and the names `RoomKit` knows it by. Its signature check
//! is the interface's, keyed by the configuration's webhook secret.

use std::net::SocketAddr;

use roomkit::providers::sms::WebhookMeta;
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_sinch::{SinchConfig, extract_sinch_meta, parse_sinch_webhook};

use crate::sms_vendor::{Keys, Options, SmsVendor};

/// Sinch's SMS provider.
#[derive(Debug)]
pub(crate) struct SinchSms;

impl SmsVendor for SinchSms {
    type Config = SinchConfig;
    type Provider = roomkit_providers_sinch::SinchSms;

    const NAME: &'static str = "sinch";
    const RECORDED_AS: &'static str = "SinchSMSProvider";
    const LABEL: &'static str = "sinch";

    /// The API token and the webhook secret, the configuration's two
    /// secrets.
    fn keyed(mut config: SinchConfig, keys: &Keys) -> SinchConfig {
        config.api_token = keys.get("api_token").cloned().flatten().unwrap_or_default();
        config.webhook_secret = keys.get("webhook_secret").cloned().flatten();
        config
    }

    fn built(config: SinchConfig, _options: &Options) -> Result<Self::Provider, ProviderError> {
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
        _options: &Options,
    ) -> Option<Result<InboundMessage, ChannelError>> {
        Some(parse_sinch_webhook(payload, channel_id).map_err(ChannelError::from))
    }

    fn webhook_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
        extract_sinch_meta(payload)
    }
}
