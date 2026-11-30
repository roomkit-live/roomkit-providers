//! Telnyx's SMS part: its configuration, how its provider is built with
//! the public key its class takes beside it, its signature check within a
//! window of the clock, its webhook readers, strict by default, and the
//! names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit::providers::sms::WebhookMeta;
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata};
use roomkit_providers_telnyx::{
    ParseTelnyxWebhookOptions, TelnyxConfig, TelnyxSmsOptions, TelnyxVerifyOptions,
    extract_telnyx_meta, parse_telnyx_webhook,
};
use serde_json::Value;

use crate::sms_vendor::{Keys, Options, SmsVendor, text_option};

/// Telnyx's SMS provider.
#[derive(Debug)]
pub(crate) struct TelnyxSms;

impl SmsVendor for TelnyxSms {
    type Config = TelnyxConfig;
    type Provider = roomkit_providers_telnyx::TelnyxSms;

    const NAME: &'static str = "telnyx";
    const RECORDED_AS: &'static str = "TelnyxSMSProvider";
    const LABEL: &'static str = "telnyx";

    fn keyed(mut config: TelnyxConfig, keys: &Keys) -> TelnyxConfig {
        config.api_key = keys.get("api_key").cloned().flatten().unwrap_or_default();
        config
    }

    /// The provider, with the public key its class takes, `public_key`.
    fn built(config: TelnyxConfig, options: &Options) -> Result<Self::Provider, ProviderError> {
        let public_key = public_key_of(options)?;
        Self::Provider::new(config, TelnyxSmsOptions { public_key })
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    /// The check of `timestamp` within `tolerance_seconds` of the clock
    /// ([`verify_options_of`]); a negative window verifies nothing.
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

    /// Python's `parse_telnyx_webhook(payload, channel_id, *, strict=True)`,
    /// `strict` read as Python's truth reads it.
    fn webhook(
        payload: &Metadata,
        channel_id: &ChannelId,
        options: &Options,
    ) -> Option<Result<InboundMessage, ChannelError>> {
        let options = ParseTelnyxWebhookOptions {
            strict: strict_of(options),
        };
        Some(parse_telnyx_webhook(payload, channel_id, options).map_err(ChannelError::from))
    }

    fn webhook_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
        extract_telnyx_meta(payload)
    }
}

/// The public key a Telnyx class takes beside its configuration,
/// `public_key`: none where left out or `None`.
///
/// # Errors
///
/// Any other value than a text.
pub(super) fn public_key_of(options: &Options) -> Result<Option<String>, ProviderError> {
    match options.get("public_key") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(key)) => Ok(Some(key.clone())),
        Some(_) => Err(ProviderError::from(
            "public_key must be a str or None".to_owned(),
        )),
    }
}

/// The arguments of a Telnyx signature check: `timestamp`, and
/// `tolerance_seconds`, a whole number of seconds; `None` for a negative
/// one, which verifies nothing, as Python's comparison of the skew with it
/// decides.
///
/// # Errors
///
/// A `TypeError` for a timestamp that is no text, or a window that is no
/// int.
pub(super) fn verify_options_of(
    options: &Options,
) -> Result<Option<TelnyxVerifyOptions>, ChannelError> {
    let timestamp = text_option(options, "timestamp")?;
    let tolerance_seconds = match options.get("tolerance_seconds") {
        None => TelnyxVerifyOptions::default().tolerance_seconds,
        Some(Value::Number(number)) if number.as_i64().is_some_and(i64::is_negative) => {
            return Ok(None);
        }
        Some(Value::Number(number)) if number.as_u64().is_some() => {
            number.as_u64().unwrap_or_default()
        }
        Some(_) => {
            return Err(ChannelError::from(RoomKitError::Type(
                "tolerance_seconds must be an int".to_owned(),
            )));
        }
    };
    Ok(Some(TelnyxVerifyOptions {
        timestamp,
        tolerance_seconds,
    }))
}

/// A Telnyx reader's `strict=True`, read as Python's truth reads it.
pub(super) fn strict_of(options: &Options) -> bool {
    match options.get("strict") {
        None => true,
        Some(Value::Null) => false,
        Some(Value::Bool(strict)) => *strict,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(members)) => !members.is_empty(),
    }
}
