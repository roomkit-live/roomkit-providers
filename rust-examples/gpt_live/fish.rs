//! Server-side credentials shared by the Fish Audio browser and headset examples.
use roomkit::ChannelError;
use roomkit_providers_fish_audio::FishAudioRealtimeConfig;
use std::env;

pub(super) fn config() -> Result<FishAudioRealtimeConfig, ChannelError> {
    let key = env::var("FISH_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .ok_or("set FISH_API_KEY to start a Fish Audio session")?;
    let mut config = FishAudioRealtimeConfig::new(key);
    config.language = env::var("FISH_LANGUAGE").ok();
    Ok(config)
}

pub(super) fn voice() -> Option<String> {
    env::var("FISH_VOICE_ID").ok()
}
