//! Show a photo, hear a description, and ask a spoken follow-up in the same conversation.
#![expect(
    clippy::print_stdout,
    reason = "The example tells the caller when to speak."
)]
mod headset;

use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions,
    model::{ChannelId, ParticipantId},
};
use roomkit_providers_local_audio::LocalAudioBackend;
use roomkit_providers_openai::realtime::{OpenAIRealtimeProvider, OpenAiRealtimeConfig};
use roomkit_realtime::{InjectImageOptions, RealtimeVoiceChannel, StartSessionOptions};
use std::{env, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), ChannelError> {
    let path = env::args_os()
        .nth(1)
        .ok_or("pass the path to a PNG or JPEG photo")?;
    let photo = std::fs::read(path)?;
    let mime = if photo.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if photo.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else {
        return Err("choose a PNG or JPEG photo".into());
    };
    let mut config = OpenAiRealtimeConfig::new(env::var("OPENAI_API_KEY")?);
    if let Ok(model) = env::var("OPENAI_REALTIME_MODEL") {
        config.model = model;
    }
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = ChannelId::new("voice")?;
    let channel = RealtimeVoiceChannel::new(
        voice.clone(),
        Arc::new(OpenAIRealtimeProvider::new(config)?),
        Arc::new(LocalAudioBackend::new(headset::audio_options()?)?),
        headset::voice_options(),
    )?;
    kit.register_channel(channel.clone())?;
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
    let result = async {
        channel
            .inject_image(
                &session,
                photo.into(),
                &InjectImageOptions {
                    mime_type: mime.into(),
                    prompt: env::var("IMAGE_PROMPT")
                        .unwrap_or_else(|_| "Describe one visible detail of this photo.".into()),
                    ..Default::default()
                },
            )
            .await?;
        println!("Ask a follow-up about the photo. Press Ctrl-C to hang up.");
        headset::wait_for_hangup(&session).await
    }
    .await;
    channel.end_session(&session).await;
    channel.close().await;
    kit.close().await?;
    result
}
