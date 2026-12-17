//! Opt-in replays with local models and recorded microphone input.
use super::*;
use roomkit::model::{EventContent, EventType, ToolCallOutcome};

#[tokio::test]
#[ignore = "requires local STT and GGUF, the selected TTS and SHERPA_STT_TEST_PCM"]
async fn offline_french_voice_agent() -> Result<(), ChannelError> {
    offline_turn(Mode::Chat, None).await
}

#[cfg(feature = "local-video")]
#[tokio::test]
#[ignore = "requires a camera, a spoken question, local models and WEBCAM_EXPECT"]
async fn offline_webcam_voice_agent() -> Result<(), ChannelError> {
    let expected = env::var("WEBCAM_EXPECT")?;
    assert_ne!(expected.trim(), "");
    offline_turn(Mode::Webcam, Some(&expected)).await
}

#[cfg(feature = "local-video")]
#[tokio::test]
#[ignore = "requires local models and a recorded greeting in SHERPA_STT_TEST_PCM"]
async fn greeting_keeps_the_webcam_closed() -> Result<(), ChannelError> {
    offline_turn(Mode::Webcam, None).await
}

#[cfg(feature = "local-video")]
#[tokio::test]
#[ignore = "requires a webcam and local models, a spoken question and WEBCAM_EXPECT, or a greeting without WEBCAM_EXPECT"]
async fn offline_people_voice_agent() -> Result<(), ChannelError> {
    let expected = env::var("WEBCAM_EXPECT").ok();
    assert_ne!(expected.as_deref(), Some(""));
    offline_turn(Mode::WebcamPeople, expected.as_deref()).await
}

async fn offline_turn(mode: Mode, expected: Option<&str>) -> Result<(), ChannelError> {
    let pcm = std::fs::read(env::var("SHERPA_STT_TEST_PCM")?)?;
    let speaker = Arc::new(MockRealtimeTransport::new());
    let options = speech::options(Arc::<MockRealtimeTransport>::clone(&speaker), None)?;
    assert!(matches!(
        options.tts.as_ref().unwrap().name(),
        "PocketTTS" | "SherpaOnnxTTS" | "LlamaCppTTS" | "PhononTTS"
    ));
    assert!(matches!(
        env::var("STT_PROVIDER")?.as_str(),
        "sherpa-onnx" | "llamacpp" | "transcribe-cpp"
    ));
    assert_eq!(
        env::var("LLM_PROVIDER").as_deref().unwrap_or("llamacpp"),
        "llamacpp"
    );
    let kit = RoomKit::new(RoomKitOptions::default());
    let model = ChannelId::new("assistant")?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    let webcam = Webcam::open(&kit, mode, false).await?;
    assistant::register(&kit, model.clone(), webcam.as_ref()).await?;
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
    feed(&input, &pcm).await?;
    let rendered = speaker.sent_audio();
    assert!(
        rendered.iter().any(|(_, pcm)| pcm.iter().any(|s| *s != 0)),
        "no synthesized speech"
    );
    if let Some(camera) = webcam {
        camera.close(&kit).await?;
        check_answer(&kit, &room, &model, expected).await?;
    }
    kit.close().await?;
    Ok(())
}

async fn feed(input: &VoiceChannelSession, pcm: &[u8]) -> Result<(), ChannelError> {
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
    Ok(())
}

async fn check_answer(
    kit: &RoomKit,
    room: &RoomId,
    model: &ChannelId,
    expected: Option<&str>,
) -> Result<(), ChannelError> {
    let timeline = kit
        .get_timeline(room, roomkit::GetTimelineOptions::default())
        .await?;
    let mut captures = 0;
    let mut answers = Vec::new();
    for event in &timeline {
        if let EventContent::ToolCall(call) = &event.content
            && call.tool_name == "describe_webcam"
        {
            assert!(expected.is_some(), "unexpected capture on a greeting");
            if event.r#type == EventType::ToolCallEnd {
                assert_eq!(call.outcome, Some(ToolCallOutcome::Served));
                captures += 1;
            }
        }
        if let EventContent::Text(text) = &event.content
            && &event.source.channel_id == model
            && (expected.is_none() || captures > 0)
        {
            println!("Voice test | assistant | {}", text.body);
            answers.push(text.body.to_lowercase());
        }
    }
    assert_eq!(captures, usize::from(expected.is_some()));
    assert!(!answers.is_empty(), "missing spoken answer");
    if let Some(expected) = expected {
        assert!(
            answers
                .iter()
                .any(|text| text.contains(&expected.to_lowercase()))
        );
    }
    Ok(())
}
