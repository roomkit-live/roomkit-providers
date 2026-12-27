//! Create one Deepgram agent connection per RoomKit voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_deepgram::{DeepgramAgentConfig, DeepgramAgentProvider};
use std::sync::Arc;

pub(super) struct Deepgram;

impl RealtimeVendor for Deepgram {
    type Provider = DeepgramAgentProvider;
    const NAME: &'static str = "deepgram_agent";
    const RAW_EVENTS: bool = true;

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let mut config: DeepgramAgentConfig =
            serde_json::from_str(json).map_err(|_| "invalid Deepgram agent configuration")?;
        config.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Box::new(move || {
            Ok(Arc::new(Self::Provider::new(config.clone())?))
        }))
    }
}
