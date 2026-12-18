//! A RoomKit conversation shared by the browser and local headset.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    model::{ChannelId, RoomId},
    voice::VoiceBackend,
};
use roomkit_providers_fish_audio::{FishAudioRealtimeConfig, FishAudioRealtimeProvider};
use roomkit_providers_gemini::live::{GeminiLiveConfig, GeminiLiveProvider};
use roomkit_providers_meta::{MetaRealtimeConfig, MetaRealtimeProvider};
use roomkit_providers_openai::live::{OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_realtime::{RealtimeVoiceChannel, RealtimeVoiceChannelOptions, RealtimeVoiceProvider};
use std::sync::Arc;

#[derive(Clone)]
pub(super) enum ProviderConfig {
    OpenAI(Box<OpenAiLiveConfig>),
    Gemini(GeminiLiveConfig),
    Meta(MetaRealtimeConfig),
    Fish(FishAudioRealtimeConfig),
}

pub(super) async fn room(
    config: ProviderConfig,
    transport: Arc<dyn VoiceBackend>,
    mut options: RealtimeVoiceChannelOptions,
) -> Result<(RoomKit, RealtimeVoiceChannel, RoomId), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("voice")?;
    let provider: Arc<dyn RealtimeVoiceProvider> = match config {
        ProviderConfig::OpenAI(config) => Arc::new(OpenAILiveProvider::new(*config)?),
        ProviderConfig::Meta(config) => {
            options.input_sample_rate = 24_000;
            options.output_sample_rate = 24_000;
            options.voice = std::env::var("META_REALTIME_VOICE").ok();
            options.system_prompt = std::env::var("SYSTEM_PROMPT")
                .ok()
                .or(options.system_prompt);
            Arc::new(MetaRealtimeProvider::new(config)?)
        }
        ProviderConfig::Fish(config) => {
            options.voice = super::fish::voice();
            options.system_prompt = std::env::var("SYSTEM_PROMPT").ok();
            Arc::new(FishAudioRealtimeProvider::new(config)?)
        }
        ProviderConfig::Gemini(config) => Arc::new(GeminiLiveProvider::new(config)?),
    };
    let channel = RealtimeVoiceChannel::new(id.clone(), provider, transport, options)?;
    kit.register_channel(channel.clone())?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    Ok((kit, channel, room.id))
}

pub(super) fn gemini_config() -> Result<GeminiLiveConfig, ChannelError> {
    let key = std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or("set GEMINI_API_KEY in the server environment before starting the call")?;
    let mut config = GeminiLiveConfig::new(key);
    if let Ok(model) = std::env::var("GEMINI_LIVE_MODEL") {
        config.model = model;
    }
    Ok(config)
}
