//! Twilio's SMS part: its configuration, how its provider is built, its
//! signature check told the URL Twilio called, its webhook readers, and the
//! names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::providers::sms::WebhookMeta;
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_twilio::{
    TwilioConfig, TwilioVerifyOptions, extract_twilio_meta, parse_twilio_webhook,
};

use crate::sms_vendor::{Keys, Options, SmsVendor, text_option};

/// Twilio's SMS provider.
#[derive(Debug)]
pub(crate) struct TwilioSms;

impl SmsVendor for TwilioSms {
    type Config = TwilioConfig;
    type Provider = roomkit_providers_twilio::TwilioSms;

    const NAME: &'static str = "twilio";
    const RECORDED_AS: &'static str = "TwilioSMSProvider";
    const LABEL: &'static str = "twilio";

    fn keyed(mut config: TwilioConfig, keys: &Keys) -> TwilioConfig {
        config.auth_token = keys
            .get("auth_token")
            .cloned()
            .flatten()
            .unwrap_or_default();
        config
    }

    fn built(config: TwilioConfig, options: &Options) -> Result<Self::Provider, ProviderError> {
        let sms = Self::Provider::new(config)?;
        Ok(
            if options.get("whatsapp").and_then(serde_json::Value::as_bool) == Some(true) {
                sms.with_whatsapp_addresses()
            } else {
                sms
            },
        )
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
    ) -> Option<Result<InboundMessage, ChannelError>> {
        Some(parse_twilio_webhook(payload, channel_id).map_err(ChannelError::from))
    }

    fn webhook_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
        extract_twilio_meta(payload)
    }
}
