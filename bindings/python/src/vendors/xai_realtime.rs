//! Build an xAI Realtime provider for each voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use std::sync::Arc;

pub(super) struct Xai;

#[derive(serde::Deserialize)]
struct Grok {
    model: String,
    base_url: String,
    voice: String,
    transcription_model: String,
}

impl RealtimeVendor for Xai {
    type Provider = roomkit_providers_openai::realtime::XAIRealtimeProvider;
    const NAME: &'static str = "xai";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Grok =
            serde_json::from_str(json).map_err(|_| "invalid xAI Realtime configuration")?;
        let mut config = roomkit_providers_openai::realtime::XaiRealtimeConfig::new(
            keys.remove("api_key").flatten().unwrap_or_default(),
        );
        config.model = options.model;
        config.base_url = options.base_url;
        config.voice = options.voice;
        config.transcription_model = options.transcription_model;
        Ok(Box::new(move || {
            Ok(Arc::new(Self::Provider::new(config.clone())?))
        }))
    }
}
