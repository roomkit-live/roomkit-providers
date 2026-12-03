//! Ask about an order, give its number, and hear its status in the same call.
use super::orders;
use roomkit::ChannelError;
use roomkit_ai::{SkillRegistry, ToolHandler};
use roomkit_realtime::RealtimeVoiceChannelOptions;
use std::sync::Arc;

pub(super) fn with_orders(
    voice: RealtimeVoiceChannelOptions,
) -> Result<RealtimeVoiceChannelOptions, ChannelError> {
    let skills = SkillRegistry::default();
    skills.register(orders::skill_dir()?)?;

    Ok(RealtimeVoiceChannelOptions {
        skills: Some(Arc::new(skills)),
        tools: Some(vec![orders::definition()]),
        tool_handler: Some(ToolHandler::new(orders::handle)),
        ..voice
    })
}

#[cfg(feature = "local-audio")]
pub(super) async fn run(
    config: roomkit_providers_openai::live::OpenAiLiveConfig,
) -> Result<(), ChannelError> {
    use super::headset;
    use roomkit::{
        AttachChannelOptions, CreateRoomOptions, RoomKit, RoomKitOptions,
        model::{ChannelId, ParticipantId},
    };
    use roomkit_providers_local_audio::LocalAudioBackend;
    use roomkit_providers_openai::live::OpenAILiveProvider;
    use roomkit_realtime::{RealtimeVoiceChannel, StartSessionOptions};

    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = ChannelId::new("voice")?;
    let provider = OpenAILiveProvider::new(config)?;
    let audio = LocalAudioBackend::new(headset::audio_options()?)?;
    let channel = RealtimeVoiceChannel::new(
        voice.clone(),
        Arc::new(provider),
        Arc::new(audio),
        with_orders(headset::voice_options())?,
    )?;
    kit.register_channel(channel.clone())?;

    let call = async {
        let room = kit.create_room(CreateRoomOptions::default()).await?;
        kit.attach_channel(&room.id, &voice, AttachChannelOptions::default())
            .await?;
        let session = channel
            .start_session(
                room.id,
                ParticipantId::new("local-user")?,
                Arc::new(()),
                StartSessionOptions::default(),
            )
            .await?;
        println!("Ask about an order, then say 1042 or 0073 when asked. Press Ctrl-C to hang up.");
        let result = headset::wait_for_hangup(&session).await;
        channel.end_session(&session).await;
        result
    }
    .await;

    channel.close().await;
    kit.close().await?;
    call
}
