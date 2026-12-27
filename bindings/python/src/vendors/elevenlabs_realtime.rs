//! Create one ElevenLabs agent connection per RoomKit voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_elevenlabs::{ElevenLabsRealtimeConfig, ElevenLabsRealtimeProvider};
use std::sync::Arc;

pub(super) struct ElevenLabs;

impl RealtimeVendor for ElevenLabs {
    type Provider = ElevenLabsRealtimeProvider;
    const NAME: &'static str = "elevenlabs_agent";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let mut config: ElevenLabsRealtimeConfig =
            serde_json::from_str(json).map_err(|_| "invalid ElevenLabs agent configuration")?;
        config.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Box::new(move || {
            Ok(Arc::new(Self::Provider::new(config.clone())?))
        }))
    }
}
