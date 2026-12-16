//! Run a recorded microphone turn through each provider pairing and a room.
mod backchannel;
mod peers;
#[cfg(feature = "sherpa-onnx")]
mod sherpa;
use super::*;
use bytes::Bytes;
use peers::Vendor;
use roomkit::{
    ConversationStore, VoiceChannelOptions,
    voice::{AudioChunk, SttProvider, TtsProvider},
};
use roomkit_ai::{AiChannel, AiChannelOptions, MockAiProvider, MockAiProviderOptions};
use roomkit_providers_deepgram::{DeepgramConfig, DeepgramSttProvider};
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use roomkit_providers_gradium::{
    GradiumSttConfig, GradiumSttProvider, GradiumTtsConfig, GradiumTtsProvider,
};
use roomkit_realtime::MockRealtimeTransport;
use std::net::SocketAddr;

fn recognition(gradium: bool, addr: SocketAddr) -> Result<Arc<dyn SttProvider>, ChannelError> {
    if gradium {
        let mut p = GradiumSttProvider::new(GradiumSttConfig::new("fixture"))?;
        p.point_at(addr)?;
        Ok(Arc::new(p))
    } else {
        let mut c = DeepgramConfig::new("fixture");
        c.model = "flux-general-multi".into();
        let mut p = DeepgramSttProvider::new(c)?;
        p.point_stream_at(addr)?;
        Ok(Arc::new(p))
    }
}
fn synthesis(gradium: bool, addr: SocketAddr) -> Result<Arc<dyn TtsProvider>, ChannelError> {
    if gradium {
        let mut p = GradiumTtsProvider::new(GradiumTtsConfig::new("fixture"))?;
        p.point_at(addr)?;
        Ok(Arc::new(p))
    } else {
        let mut c = ElevenLabsConfig::new("fixture");
        c.output_format = "pcm_16000".into();
        c.stream_input = true;
        let mut p = ElevenLabsTtsProvider::new(c)?;
        p.point_at(addr)?;
        Ok(Arc::new(p))
    }
}

#[tokio::test]
async fn gradium_recognition_works_with_elevenlabs() -> Result<(), ChannelError> {
    run_pair(true, false, false).await
}
#[tokio::test]
async fn flux_works_with_gradium_synthesis() -> Result<(), ChannelError> {
    run_pair(false, true, false).await
}
#[tokio::test]
async fn gradium_works_on_both_sides() -> Result<(), ChannelError> {
    run_pair(true, true, false).await
}

#[tokio::test]
async fn local_energy_vad_works_with_gradium_recognition() -> Result<(), ChannelError> {
    run_pair(true, true, true).await
}
#[tokio::test]
async fn local_energy_vad_works_with_flux_recognition() -> Result<(), ChannelError> {
    run_pair(false, true, true).await
}

async fn run_pair(
    gradium_input: bool,
    gradium_output: bool,
    local_vad: bool,
) -> Result<(), ChannelError> {
    let (stt, reader) = peers::serve(if gradium_input {
        Vendor::GradiumStt
    } else {
        Vendor::Flux
    })
    .await?;
    let (tts, writer) = peers::serve(if gradium_output {
        Vendor::GradiumTts(Some("Hello there."))
    } else {
        Vendor::ElevenLabs
    })
    .await?;
    let kit = RoomKit::new(RoomKitOptions::default());
    let model_id = ChannelId::new("assistant")?;
    let model = MockAiProvider::new(MockAiProviderOptions {
        responses: vec!["Hello there.".into()],
        streaming: true,
        ..Default::default()
    });
    kit.register_channel(AiChannel::new(
        model_id.clone(),
        model,
        AiChannelOptions::default(),
    )?)?;
    replay_room(
        &kit,
        &model_id,
        recognition(gradium_input, stt)?,
        synthesis(gradium_output, tts)?,
        local_vad,
    )
    .await?;
    reader.await??;
    writer.await??;
    Ok(())
}

#[tokio::test]
#[ignore = "loads a real GGUF with the local llama.cpp server"]
async fn local_llm_speaks_through_the_voice_channel() -> Result<(), ChannelError> {
    assert_eq!(
        env::var("LLM_PROVIDER").as_deref().unwrap_or("llamacpp"),
        "llamacpp"
    );
    let kit = RoomKit::new(RoomKitOptions::default());
    let id = ChannelId::new("assistant")?;
    assistant::register(&kit, id.clone(), None).await?;
    let (stt, reader) = peers::serve(Vendor::Flux).await?;
    let (tts, writer) = peers::serve(Vendor::GradiumTts(None)).await?;
    replay_room(
        &kit,
        &id,
        recognition(false, stt)?,
        synthesis(true, tts)?,
        false,
    )
    .await?;
    reader.await??;
    writer.await??;
    Ok(())
}

async fn replay_room(
    kit: &RoomKit,
    model_id: &ChannelId,
    stt: Arc<dyn SttProvider>,
    tts: Arc<dyn TtsProvider>,
    local_vad: bool,
) -> Result<(), ChannelError> {
    let speaker = Arc::new(MockRealtimeTransport::new());
    let voice_id = ChannelId::new("voice")?;
    let voice = VoiceChannel::new(
        voice_id.clone(),
        VoiceChannelOptions {
            pipeline: local_vad.then(|| roomkit::voice::pipeline::AudioPipelineConfig {
                vad: Some(Arc::new(
                    roomkit::voice::pipeline::EnergyVadProvider::default(),
                )),
                ..Default::default()
            }),
            stt: Some(stt),
            tts: Some(tts),
            backend: Some(Arc::<MockRealtimeTransport>::clone(&speaker)),
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    kit.attach_channel(&room, model_id, AttachChannelOptions::default())
        .await?;
    let link = kit
        .attach_channel(&room, &voice_id, AttachChannelOptions::default())
        .await?;
    let session = headset_session(kit, &room, voice_id).await?;
    let roster = kit.store().list_participants(&room).await?;
    assert_eq!(roster.len(), 1);
    assert_eq!(
        roster.first().map(|caller| &caller.id),
        Some(&session.participant_id)
    );
    let input = voice.bind_session(session, &room, link)?;
    let frames = if local_vad {
        vec![500i16.to_le_bytes().repeat(1280), vec![0; 17_920]]
    } else {
        vec![vec![0; 2560]]
    };
    for frame in frames {
        input
            .feed_audio(AudioChunk::new(Bytes::from(frame)))
            .await?;
    }
    input.finish_input();
    tokio::time::timeout(std::time::Duration::from_secs(30), input.wait()).await??;
    assert_eq!(
        speaker
            .sent_audio()
            .into_iter()
            .flat_map(|(_, b)| b.to_vec())
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    kit.close().await?;
    Ok(())
}

#[test]
fn the_example_reads_only_credentials_for_the_selected_pair() {
    // Re-enter this test in a child so concurrently running tests keep their environment.
    const CHECK: &str = "ROOMKIT_CHECK_VOICE_SELECTION";
    if env::var_os(CHECK).is_some() {
        let options = speech::options(Arc::new(MockRealtimeTransport::new()), None).unwrap();
        let local_vad = options.pipeline.and_then(|p| p.vad);
        assert_eq!(
            local_vad.as_ref().map(|v| v.name()),
            (env::var_os("VOICE_VAD").is_some()
                || env::var("STT_PROVIDER").as_deref() == Ok("llamacpp"))
            .then_some("EnergyVADProvider")
        );
        let stt = options.stt.unwrap();
        let tts = options.tts.unwrap();
        assert_eq!(stt.name(), env::var("EXPECTED_STT").unwrap());
        assert_eq!(tts.name(), env::var("EXPECTED_TTS").unwrap());
        return;
    }
    for (stt, tts, expected_stt, expected_tts) in [
        ("gradium", "elevenlabs", "GradiumSTT", "ElevenLabsTTS"),
        ("deepgram", "gradium", "DeepgramSTT", "GradiumTTS"),
        ("gradium", "llamacpp", "GradiumSTT", "LlamaCppTTS"),
        ("llamacpp", "llamacpp", "LlamaCppSTT", "LlamaCppTTS"),
        ("llamacpp", "phonon", "LlamaCppSTT", "PhononTTS"),
        ("gradium", "gradium", "GradiumSTT", "GradiumTTS"),
    ] {
        let mut child = std::process::Command::new(env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "combinations::the_example_reads_only_credentials_for_the_selected_pair",
            ])
            .env_clear()
            .env(CHECK, "1")
            .env("GRADIUM_API_KEY", "fixture")
            .env("STT_PROVIDER", stt)
            .env("TTS_PROVIDER", tts)
            .env("EXPECTED_STT", expected_stt)
            .env("EXPECTED_TTS", expected_tts);
        if stt == "deepgram" {
            child
                .env("DEEPGRAM_API_KEY", "fixture")
                .env("DEEPGRAM_MODEL", "flux-general-multi");
        }
        if stt == "gradium" {
            child.env("VOICE_VAD", "energy");
        }
        if stt == "llamacpp" {
            child
                .env("STT_BASE_URL", "http://localhost:8083/v1")
                .env("STT_MODEL", "asr");
        }
        if tts == "llamacpp" {
            child
                .env("TTS_BASE_URL", "http://localhost:8081/v1")
                .env("TTS_MODEL", "speech");
        }
        if tts == "elevenlabs" {
            child.env("ELEVENLABS_API_KEY", "fixture");
        }
        assert!(child.status().unwrap().success());
    }
}

#[cfg(feature = "sherpa-onnx")]
#[tokio::test]
#[ignore = "requires local STT and GGUF, the selected TTS and SHERPA_STT_TEST_PCM"]
async fn offline_french_voice_agent() -> Result<(), ChannelError> {
    offline_turn(None).await
}

#[cfg(all(feature = "sherpa-onnx", feature = "local-video"))]
#[tokio::test]
#[ignore = "requires a camera, a spoken question, local models and WEBCAM_EXPECT"]
async fn offline_webcam_voice_agent() -> Result<(), ChannelError> {
    let expected = env::var("WEBCAM_EXPECT")?;
    assert_ne!(expected.trim(), "");
    offline_turn(Some(&expected)).await
}

#[cfg(feature = "sherpa-onnx")]
async fn offline_turn(expected: Option<&str>) -> Result<(), ChannelError> {
    let pcm = std::fs::read(env::var("SHERPA_STT_TEST_PCM")?)?;
    let speaker = Arc::new(MockRealtimeTransport::new());
    let options = speech::options(Arc::<MockRealtimeTransport>::clone(&speaker), None)?;
    assert!(matches!(
        options.tts.as_ref().unwrap().name(),
        "PocketTTS" | "SherpaOnnxTTS" | "LlamaCppTTS"
    ));
    assert!(matches!(
        env::var("STT_PROVIDER")?.as_str(),
        "sherpa-onnx" | "llamacpp"
    ));
    assert_eq!(
        env::var("LLM_PROVIDER").as_deref().unwrap_or("llamacpp"),
        "llamacpp"
    );
    let kit = RoomKit::new(RoomKitOptions::default());
    let model = ChannelId::new("assistant")?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let webcam = Webcam::attach(&kit, &room, expected.is_some()).await?;
    let tool = webcam.as_ref().map(Webcam::tool);
    assistant::register(&kit, model.clone(), tool).await?;
    let voice_id = ChannelId::new("voice")?;
    let voice = VoiceChannel::new(voice_id.clone(), options)?;
    kit.register_channel(framework_aware(voice.clone()))?;
    kit.attach_channel(&room, &model, AttachChannelOptions::default())
        .await?;
    let binding = kit
        .attach_channel(&room, &voice_id, AttachChannelOptions::default())
        .await?;
    let session = headset_session(&kit, &room, voice_id).await?;
    let input = voice.bind_session(session, &room, binding)?;
    for samples in pcm.chunks(640) {
        input
            .feed_audio(AudioChunk::new(Bytes::copy_from_slice(samples)))
            .await?;
    }
    input
        .feed_audio(AudioChunk::new(Bytes::from(vec![0; 32_000])))
        .await?;
    input.finish_input();
    tokio::time::timeout(std::time::Duration::from_secs(80), input.wait()).await??;
    let rendered = speaker.sent_audio();
    assert!(
        rendered.iter().any(|(_, pcm)| pcm.iter().any(|s| *s != 0)),
        "no synthesized speech"
    );
    if let Some(camera) = webcam {
        camera.close(&kit).await?;
    }
    if let Some(expected) = expected {
        check_answer(&kit, &room, &model, expected).await?;
    }
    kit.close().await?;
    Ok(())
}

#[cfg(feature = "sherpa-onnx")]
async fn check_answer(
    kit: &RoomKit,
    room: &RoomId,
    model: &ChannelId,
    expected: &str,
) -> Result<(), ChannelError> {
    let timeline = kit
        .get_timeline(room, roomkit::GetTimelineOptions::default())
        .await?;
    let mut answers = Vec::new();
    for event in &timeline {
        if let roomkit::model::EventContent::Text(t) = &event.content {
            println!("Voice test | {} | {}", event.source.channel_id, t.body);
            if &event.source.channel_id == model {
                answers.push(t.body.to_lowercase());
            }
        }
    }
    assert!(
        answers
            .iter()
            .any(|answer| answer.contains(&expected.to_lowercase()))
    );
    Ok(())
}
