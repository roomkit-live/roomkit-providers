//! Record a finite local take through the real model without opening any devices.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{ChannelId, ParticipantId},
    voice::{AudioChunk, VoiceSession, VoiceSessionOptions, pipeline::AudioPipelineConfig},
};
use std::{env, fs, path::PathBuf, sync::Arc};

#[tokio::test]
#[ignore = "requires DEBUG_TAPS_DIR, DENOISE=dpdfnet, the model, and DENOISE_TEST_PCM (16 kHz mono speech)"]
async fn compare_a_recorded_take_through_the_real_pipeline() -> Result<(), ChannelError> {
    let taps = super::selected()?.ok_or("set DEBUG_TAPS_DIR")?;
    let dir = PathBuf::from(&taps.output_dir);
    let denoiser = super::super::denoise::selected()?.ok_or("set DENOISE=dpdfnet")?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("mic")?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let voice = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            pipeline: Some(AudioPipelineConfig {
                debug_taps: Some(taps),
                denoiser: Some(denoiser),
                ..Default::default()
            }),
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let binding = kit
        .attach_channel(&room, &id, AttachChannelOptions::default())
        .await?;
    let session = Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        ParticipantId::new("caller")?,
        id,
        VoiceSessionOptions::default(),
    ));
    let input = voice.bind_session(session, &room, binding)?;
    let source = fs::read(env::var("DENOISE_TEST_PCM")?)?;
    for chunk in source.chunks(640) {
        input
            .feed_audio(AudioChunk::new(chunk.to_vec().into()))
            .await?;
    }
    input.finish_input();
    input.wait().await?;
    kit.close().await?;
    let before = fs::read(dir.join("headset_01_raw.wav"))?;
    let after = fs::read(dir.join("headset_04_post_denoiser.wav"))?;
    assert_eq!(before.get(44..), Some(source.as_slice()));
    assert_eq!(before.get(..44), after.get(..44));
    assert_eq!(before.len(), after.len());
    assert_ne!(before, after);
    Ok(())
}
