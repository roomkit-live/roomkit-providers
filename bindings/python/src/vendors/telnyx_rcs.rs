//! Telnyx's RCS part: its configuration, how its provider is built with
//! the public key its class takes beside it, its signature check within a
//! window of the clock, read as the SMS part reads it, its webhook reader,
//! strict by default, and the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_telnyx::{
    ParseTelnyxWebhookOptions, TelnyxRcsConfig, TelnyxRcsOptions, parse_telnyx_rcs_webhook,
};

use super::telnyx_sms::{public_key_of, strict_of, verify_options_of};
use crate::rcs_vendor::RcsVendor;
use crate::sms_vendor::{Keys, Options};

/// Telnyx's RCS provider.
#[derive(Debug)]
pub(crate) struct TelnyxRcs;

impl RcsVendor for TelnyxRcs {
    type Config = TelnyxRcsConfig;
    type Provider = roomkit_providers_telnyx::TelnyxRcs;

    const NAME: &'static str = "telnyx";
    const RECORDED_AS: &'static str = "TelnyxRCSProvider";
    const LABEL: &'static str = "telnyx";

    fn keyed(mut config: TelnyxRcsConfig, keys: &Keys) -> TelnyxRcsConfig {
        config.api_key = keys.get("api_key").cloned().flatten().unwrap_or_default();
        config
    }

    /// The provider, with the public key its class takes, `public_key`.
    fn built(config: TelnyxRcsConfig, options: &Options) -> Result<Self::Provider, ProviderError> {
        let public_key = public_key_of(options)?;
        Self::Provider::new(config, TelnyxRcsOptions { public_key })
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    /// The SMS part's reading of the check's arguments: a negative window
    /// verifies nothing, as Python's comparison of the skew with it decides.
    fn verified(
        provider: &Self::Provider,
        payload: &[u8],
        signature: &str,
        options: &Options,
        now: Option<f64>,
    ) -> Result<bool, ChannelError> {
        let Some(options) = verify_options_of(options)? else {
            return Ok(false);
        };
        match now {
            Some(now) => provider.verify_signature_at(payload, signature, options, now),
            None => provider.verify_signature(payload, signature, options),
        }
    }

    /// Python's `parse_telnyx_rcs_webhook(payload, channel_id, *,
    /// strict=True)`, `strict` read as Python's truth reads it.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        options: &Options,
    ) -> Result<InboundMessage, ChannelError> {
        let options = ParseTelnyxWebhookOptions {
            strict: strict_of(options),
        };
        parse_telnyx_rcs_webhook(payload, channel_id, options).map_err(ChannelError::from)
    }
}
