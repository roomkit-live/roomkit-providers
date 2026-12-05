//! Exercise the example's delivery call without credentials or audio devices.
use super::*;
use futures_util::FutureExt;
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, GetTimelineOptions, RoomKitOptions, VoiceChannel,
    VoiceChannelOptions, framework_aware,
    model::{EventContent, ParticipantId},
    voice::{AudioFrame, AudioFrameOptions, VoiceSessionOptions},
};
use roomkit_ai::{AiChannel, AiChannelOptions, MockAiProvider, MockAiProviderOptions};

#[tokio::test(start_paused = true)]
async fn the_voice_room_publishes_one_reminder_and_the_addressed_assistant_answers()
-> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = ChannelId::new("voice")?;
    let assistant = ChannelId::new("claude")?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    kit.register_channel(framework_aware(VoiceChannel::new(
        voice.clone(),
        VoiceChannelOptions::default(),
    )?))?;
    let model = MockAiProvider::new(MockAiProviderOptions {
        responses: vec!["Your tea is ready.".into()],
        ..Default::default()
    });
    kit.register_channel(AiChannel::new(
        assistant.clone(),
        model.clone(),
        AiChannelOptions::default(),
    )?)?;
    for channel in [&voice, &assistant] {
        kit.attach_channel(&room, channel, AttachChannelOptions::default())
            .await?;
    }
    let session = Arc::new(VoiceSession::new(
        "headset".into(),
        room.clone(),
        ParticipantId::new("caller")?,
        voice.clone(),
        VoiceSessionOptions::default(),
    ));

    let started = Arc::new(Notify::new());
    let callback = notify_when_playing(Arc::clone(&started));
    let mut frame = AudioFrame::new(vec![0, 0].into(), AudioFrameOptions::default())?;
    frame.metadata.insert("played_bytes".into(), 0.into());
    callback(Arc::clone(&session), &frame);
    assert!(started.notified().now_or_never().is_none());
    frame.metadata.insert("played_bytes".into(), 2.into());
    callback(Arc::clone(&session), &frame);
    assert!(started.notified().now_or_never().is_some());

    let rendered = tokio::time::Instant::now();
    deliver(&kit, &session, &assistant).await?;
    assert_eq!(rendered.elapsed(), Duration::from_secs(1));
    let timeline = kit
        .get_timeline(&room, GetTimelineOptions::default())
        .await?;
    let messages: Vec<_> = timeline
        .iter()
        .filter_map(|event| {
            if let EventContent::Text(text) = &event.content {
                Some((
                    &event.source.channel_id,
                    text.body.as_str(),
                    event.addressed_to.as_deref(),
                ))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[0],
        (&voice, MESSAGE, Some(std::slice::from_ref(&assistant)))
    );
    assert_eq!(
        (messages[1].0, messages[1].1),
        (&assistant, "Your tea is ready.")
    );
    assert_eq!(model.calls().len(), 1);
    kit.close().await?;
    Ok(())
}
