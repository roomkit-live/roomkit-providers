//! Build an independent Fish Audio Realtime provider for each caller.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_fish_audio::{FishAudioRealtimeConfig, FishAudioRealtimeProvider};
use std::sync::Arc;

pub(super) struct FishAudio;

#[derive(serde::Deserialize)]
struct Config {
    model: String,
    base_url: String,
    language: Option<String>,
}

impl RealtimeVendor for FishAudio {
    type Provider = FishAudioRealtimeProvider;
    const NAME: &'static str = "fish_audio";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid Fish Audio realtime configuration")?;
        let mut config =
            FishAudioRealtimeConfig::new(keys.remove("api_key").flatten().unwrap_or_default());
        config.model = options.model;
        config.base_url = options.base_url;
        config.language = options.language;
        Ok(Box::new(move || {
            Ok(Arc::new(FishAudioRealtimeProvider::new(config.clone())?))
        }))
    }
}
