//! Build a Gemini Live provider for each voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_gemini::live::{GeminiLiveConfig, GeminiLiveProvider};
use std::sync::Arc;

pub(super) struct Gemini;

#[derive(serde::Deserialize)]
struct Config {
    model: String,
    base_url: Option<String>,
    live_captions: bool,
}

impl RealtimeVendor for Gemini {
    type Provider = GeminiLiveProvider;
    const NAME: &'static str = "gemini";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid Gemini Live configuration")?;
        let mut config =
            GeminiLiveConfig::new(keys.remove("api_key").flatten().unwrap_or_default());
        config.model = options.model;
        config.live_captions = options.live_captions;
        if let Some(url) = options.base_url {
            config.base_url = url;
        }
        Ok(Box::new(move || {
            Ok(Arc::new(GeminiLiveProvider::new(config.clone())?))
        }))
    }
}
