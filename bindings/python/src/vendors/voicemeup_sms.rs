//! VoiceMeUp's SMS part: its configuration, how its provider is built, the
//! split MMS it joins, timed by the package, its webhook reader, and the
//! names `RoomKit` knows it by. It signs no webhook: its check is the
//! interface's, which raises, and it has no parser of a vendor's name.

use std::net::SocketAddr;

use roomkit::RoomKitError;
use roomkit::providers::sms::WebhookMeta;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, Metadata};
use roomkit_providers_voicemeup::{Untimed, VoiceMeUpConfig, extract_voicemeup_meta};

use crate::sms_vendor::{Keys, Options, Parsed, SmsVendor, TimedOut};

/// VoiceMeUp's SMS provider.
#[derive(Debug)]
pub(crate) struct VoiceMeUpSms;

impl SmsVendor for VoiceMeUpSms {
    type Config = VoiceMeUpConfig;
    type Provider = roomkit_providers_voicemeup::VoiceMeUpSms;

    const NAME: &'static str = "voicemeup";
    const RECORDED_AS: &'static str = "VoiceMeUpSMSProvider";
    const LABEL: &'static str = "voicemeup";

    fn keyed(mut config: VoiceMeUpConfig, keys: &Keys) -> VoiceMeUpConfig {
        config.auth_token = keys
            .get("auth_token")
            .cloned()
            .flatten()
            .unwrap_or_default();
        config
    }

    fn built(config: VoiceMeUpConfig, _options: &Options) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    fn webhook_meta(payload: &Metadata) -> Result<WebhookMeta, RoomKitError> {
        extract_voicemeup_meta(payload)
    }

    fn untimed(
        provider: &Self::Provider,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Option<Result<Parsed, RoomKitError>> {
        let parsed = provider.parse_inbound_untimed(payload, channel_id);
        Some(parsed.map(|parsed| match parsed {
            Untimed::Message(message) => Parsed::Message(message),
            Untimed::Joined(message, key) => Parsed::Joined(message, key),
            Untimed::Kept(key) => Parsed::Kept(key),
        }))
    }

    fn timed_out(provider: &Self::Provider, key: &str) -> Option<TimedOut> {
        let taken = provider.take_timed_out(key)?;
        Some(TimedOut {
            message: taken.message,
            sender: taken.sender,
        })
    }
}
