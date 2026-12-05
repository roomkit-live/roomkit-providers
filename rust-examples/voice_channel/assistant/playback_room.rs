//! Replay the same kind of internal playback record a voice interruption commits.
use super::playback;
use roomkit::{
    ChannelError, ProcessInboundOptions, RoomKit, RoomKitOptions,
    model::{
        ChannelId, ChannelType, EventSource, EventStatus, InboundMessage, RoomEvent, TextContent,
        Visibility,
    },
    testing::{RecordingTransport, RecordingTransportOptions},
};
use roomkit_ai::{AiChannel, AiMessageContent, MockAiProvider, MockAiProviderOptions};

#[tokio::test]
async fn an_interrupted_answer_keeps_its_marker_without_putting_instructions_in_the_callers_words()
-> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = ChannelId::new("voice")?;
    let agent = ChannelId::new("assistant")?;
    let llm = MockAiProvider::new(MockAiProviderOptions {
        responses: vec!["Blue, red and green.".into()],
        streaming: true,
        ..Default::default()
    });
    kit.register_channel(RecordingTransport::new(
        voice.clone(),
        ChannelType::VOICE,
        RecordingTransportOptions::default(),
    ))?;
    kit.register_channel(AiChannel::new(
        agent.clone(),
        llm.clone(),
        Default::default(),
    )?)?;
    playback::install(&kit, agent.clone())?;
    let room = kit.create_room(Default::default()).await?.id;
    for id in [&voice, &agent] {
        kit.attach_channel(&room, id, Default::default()).await?;
    }
    let say = |text: &str| {
        kit.process_inbound(
            InboundMessage::new(voice.clone(), "caller", TextContent::new(text)),
            ProcessInboundOptions {
                room_id: Some(room.clone()),
                ..Default::default()
            },
        )
    };
    let answer = say("Name three colors.")
        .await?
        .response_events
        .pop()
        .unwrap();
    let mut cut = RoomEvent::new(
        room.clone(),
        EventSource::new(voice.clone(), ChannelType::VOICE),
        answer.content,
    );
    cut.visibility = Visibility::Internal;
    cut.status = EventStatus::Delivered;
    cut.metadata = serde_json::from_value(serde_json::json!({
        "interrupted": true, "played_ms": 500, "played_percentage": 25,
        "answer_channel_id": agent, "answer_responds_to": answer.responds_to,
    }))?;
    kit.commit_event(&room, cut, Default::default()).await?;
    say("Where did I stop you?").await?;
    let requests = llm.calls();
    assert_eq!(requests.len(), 2);
    let request = &requests[1];
    assert_eq!(
        request.messages.last().unwrap().content,
        AiMessageContent::Text("Where did I stop you?".into())
    );
    assert!(request.messages.iter().any(|m| {
        m.content
            .text()
            .contains("[The person cut you off during this answer")
    }));
    assert!(
        request
            .system_prompt
            .as_deref()
            .unwrap_or_default()
            .contains("playback marker")
    );
    kit.close().await?;
    Ok(())
}
