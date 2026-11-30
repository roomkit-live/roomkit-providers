//! Twilio's RCS part: its configuration, how its provider is built, its
//! signature check told the URL Twilio called, its webhook reader, and the
//! names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_twilio::{TwilioRcsConfig, TwilioVerifyOptions, parse_twilio_rcs_webhook};

use crate::rcs_vendor::RcsVendor;
use crate::sms_vendor::{Keys, Options, text_option};

/// Twilio's RCS provider.
#[derive(Debug)]
pub(crate) struct TwilioRcs;

impl RcsVendor for TwilioRcs {
    type Config = TwilioRcsConfig;
    type Provider = roomkit_providers_twilio::TwilioRcs;

    const NAME: &'static str = "twilio";
    const RECORDED_AS: &'static str = "TwilioRCSProvider";
    const LABEL: &'static str = "twilio";

    fn keyed(mut config: TwilioRcsConfig, keys: &Keys) -> TwilioRcsConfig {
        config.auth_token = keys
            .get("auth_token")
            .cloned()
            .flatten()
            .unwrap_or_default();
        config
    }

    fn built(config: TwilioRcsConfig, _options: &Options) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    fn verified(
        provider: &Self::Provider,
        payload: &[u8],
        signature: &str,
        options: &Options,
        _now: Option<f64>,
    ) -> Result<bool, ChannelError> {
        let options = TwilioVerifyOptions {
            timestamp: text_option(options, "timestamp")?,
            url: text_option(options, "url")?,
        };
        provider.verify_signature(payload, signature, options)
    }

    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        _options: &Options,
    ) -> Result<InboundMessage, ChannelError> {
        parse_twilio_rcs_webhook(payload, channel_id).map_err(ChannelError::from)
    }
}
