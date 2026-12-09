//! Record a finite local take through the real model without opening any devices.
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{ChannelId, ParticipantId},
    voice::{AudioChunk, VoiceSession, VoiceSessionOptions, pipeline::AudioPipelineConfig},
};
use std::{env, fs, path::PathBuf, sync::Arc};

#[tokio::test]
#[ignore = "requires DEBUG_TAPS_DIR, a local DENOISE model, and DENOISE_TEST_PCM (16 kHz mono speech)"]
async fn compare_a_recorded_take_through_the_real_pipeline() -> Result<(), ChannelError> {
    let mut pipeline = AudioPipelineConfig::default();
    super::configure(&mut pipeline, false, false)?;
    let with_gain = pipeline.agc.is_some() || pipeline.agc_config.is_some();
    let taps = pipeline.debug_taps.as_ref().ok_or("set DEBUG_TAPS_DIR")?;
    let dir = PathBuf::from(&taps.output_dir);
    assert!(pipeline.denoiser.is_some(), "select a local denoiser");
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("mic")?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let voice = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            pipeline: Some(pipeline),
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
    let denoiser_input = if with_gain {
        let gained = fs::read(dir.join("headset_03_post_agc.wav"))?;
        assert_ne!(before, gained);
        gained
    } else {
        before
    };
    assert_ne!(denoiser_input, after);
    Ok(())
}
