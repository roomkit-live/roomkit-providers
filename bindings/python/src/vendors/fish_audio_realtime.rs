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
    local_port: Option<u16>,
    base_url: String,
    language: Option<String>,
}

impl RealtimeVendor for FishAudio {
    type Provider = FishAudioRealtimeProvider;
    const NAME: &'static str = "fish_audio";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid Fish Audio realtime configuration")?;
        let key = keys.remove("api_key").flatten().unwrap_or_default();
        let mut config = if let Some(port) = options.local_port {
            let local = FishAudioRealtimeConfig::local(port);
            if !key.is_empty() || options.base_url != local.base_url {
                return Err("use local() without credentials for Fish local".into());
            }
            local
        } else {
            FishAudioRealtimeConfig::new(key)
        };
        config.model = options.model;
        config.base_url = options.base_url;
        config.language = options.language;
        Ok(Box::new(move || {
            Ok(Arc::new(FishAudioRealtimeProvider::new(config.clone())?))
        }))
    }
}
