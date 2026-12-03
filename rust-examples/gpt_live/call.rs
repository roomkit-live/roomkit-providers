//! A RoomKit conversation shared by the browser and local headset.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    model::{ChannelId, RoomId},
    voice::VoiceBackend,
};
use roomkit_providers_openai::live::{OpenAILiveProvider, OpenAiLiveConfig};
use roomkit_realtime::{RealtimeVoiceChannel, RealtimeVoiceChannelOptions};
use std::sync::Arc;

pub(super) async fn room(
    config: OpenAiLiveConfig,
    transport: Arc<dyn VoiceBackend>,
    options: RealtimeVoiceChannelOptions,
) -> Result<(RoomKit, RealtimeVoiceChannel, RoomId), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("voice")?;
    let channel = RealtimeVoiceChannel::new(
        id.clone(),
        Arc::new(OpenAILiveProvider::new(config)?),
        transport,
        options,
    )?;
    kit.register_channel(channel.clone())?;
    let room = kit.create_room(CreateRoomOptions::default()).await?;
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await?;
    Ok((kit, channel, room.id))
}
