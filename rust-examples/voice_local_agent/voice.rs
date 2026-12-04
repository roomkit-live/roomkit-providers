//! A microphone and an assistant in the same room. `VoiceChannel` runs the speech pipeline.
use super::{
    assistant::Assistant,
    device,
    diagnostics::{Diagnostics, MeasuredSpeech},
    input::Audio,
    recognition::{MeasuredStt, RecognitionTiming},
};
use futures_util::TryStreamExt;
use roomkit::{
    AttachChannelOptions, ChannelError, CreateRoomOptions, RoomKit, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceBackend, VoiceChannelSession, VoiceSession, VoiceSessionOptions},
};
use roomkit_providers_anthropic::Anthropic;
use roomkit_providers_deepgram::DeepgramSttProvider;
use roomkit_providers_elevenlabs::ElevenLabsTtsProvider;
use roomkit_providers_local_audio::LocalAudioBackend;
use std::{sync::Arc, time::Instant};

pub(super) async fn run(
    assistant: Assistant<Anthropic>,
    stt: DeepgramSttProvider,
    tts: ElevenLabsTtsProvider,
    recording: Option<Audio>,
    startup: Instant,
) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let mic = ChannelId::new("transcript")?;
    let model = ChannelId::new("claude")?;
    let room = RoomId::new("local-voice")?;
    let backend = Arc::new(device::open(recording.is_some())?);
    let metrics = Arc::new(RecognitionTiming::default());
    let diagnostics = Diagnostics::observe(&kit, &backend, &metrics)?;
    let voice = VoiceChannel::new(
        mic.clone(),
        VoiceChannelOptions {
            stt: Some(Arc::new(MeasuredStt(stt, metrics))),
            tts: Some(Arc::new(MeasuredSpeech(tts, diagnostics.clone()))),
            backend: Some(Arc::<LocalAudioBackend>::clone(&backend)),
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let (_, models) = assistant.register(&kit, &model)?;
    kit.create_room(CreateRoomOptions {
        room_id: Some(room.clone()),
        ..Default::default()
    })
    .await?;
    kit.attach_channel(&room, &model, AttachChannelOptions::default())
        .await?;
    let binding = kit
        .attach_channel(&room, &mic, AttachChannelOptions::default())
        .await?;
    let session = Arc::new(VoiceSession::new(
        "local".into(),
        room.clone(),
        ParticipantId::new("speaker")?,
        mic,
        VoiceSessionOptions::default(),
    ));
    let input = voice.bind_session(Arc::clone(&session), &room, binding)?;
    let live = async {
        backend.accept_shared(session, Arc::new(())).await?;
        println!("Listening (local setup {} ms). Speak over the reply to interrupt. Press Ctrl+C to quit.", startup.elapsed().as_millis());
        tokio::select! {
            biased;
            result = diagnostics.failed() => result,
            result = input.wait() => result.and(diagnostics.check()),
            result = feed(recording, &input) => result.and(diagnostics.check()),
            stopped = tokio::signal::ctrl_c() => stopped.map_err(Into::into),
        }
    }.await;
    diagnostics.closing();
    let closed = kit.close().await;
    diagnostics.finish();
    if let Some(models) = models {
        models.close().await;
    }
    live.and(closed.map_err(Into::into))
        .and(diagnostics.check())
}

async fn feed(recording: Option<Audio>, input: &VoiceChannelSession) -> Result<(), ChannelError> {
    let Some(mut audio) = recording else {
        return std::future::pending().await;
    };
    while let Some(chunk) = audio.try_next().await? {
        input.feed_audio(chunk).await?;
    }
    input.finish_input();
    input.wait().await
}
