//! Replay the same kind of internal playback record a voice interruption commits.
use super::playback;
use roomkit::{
    AttachChannelOptions, ChannelError, CommitEventOptions, CreateRoomOptions,
    ProcessInboundOptions, RoomKit, RoomKitOptions,
    model::{
        ChannelId, ChannelType, EventSource, EventStatus, InboundMessage, RoomEvent, TextContent,
        Visibility,
    },
    testing::{RecordingTransport, RecordingTransportOptions},
};
use roomkit_ai::{
    AiChannel, AiChannelOptions, AiMessageContent, MockAiProvider, MockAiProviderOptions,
};

#[tokio::test]
async fn the_off_mode_hides_playback_metadata_from_every_model_turn() -> Result<(), ChannelError> {
    for mode in ["brief", "off", "full"] {
        check_room(mode).await?;
    }
    Ok(())
}

async fn check_room(mode: &str) -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let voice = ChannelId::new("voice")?;
    let agent = ChannelId::new("assistant")?;
    let llm = MockAiProvider::new(MockAiProviderOptions {
        responses: vec![
            "Blue, red and green.".into(),
            "You interrupted my answer.".into(),
            "What next?".into(),
        ],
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
        AiChannelOptions {
            system_prompt: Some(playback::configure(&kit, &agent, mode)?),
            ..Default::default()
        },
    )?)?;
    let room = kit.create_room(CreateRoomOptions::default()).await?.id;
    for id in [&voice, &agent] {
        kit.attach_channel(&room, id, AttachChannelOptions::default())
            .await?;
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
    for (text, played_ms) in [("Name three colors.", 500), ("Where did I stop you?", 700)] {
        let answer = say(text).await?.response_events.pop().unwrap();
        let mut cut = RoomEvent::new(
            room.clone(),
            EventSource::new(voice.clone(), ChannelType::VOICE),
            answer.content,
        );
        cut.visibility = Visibility::Internal;
        cut.status = EventStatus::Delivered;
        cut.metadata = serde_json::from_value(serde_json::json!({
            "interrupted": true, "played_ms": played_ms, "played_percentage":25,
            "answer_channel_id":agent, "answer_responds_to":answer.responds_to,
        }))?;
        kit.commit_event(&room, cut, CommitEventOptions::default())
            .await?;
    }
    say("Tell me more.").await?;
    let requests = llm.calls();
    assert_eq!(requests.len(), 3);
    for (request, caller) in requests
        .iter()
        .skip(1)
        .zip(["Where did I stop you?", "Tell me more."])
    {
        assert_eq!(request.system_prompt, requests[0].system_prompt);
        assert!(
            request
                .messages
                .iter()
                .any(|m| m.content.text().contains("Blue, red and green."))
        );
        let last = &request.messages.last().unwrap().content;
        if mode == "full" {
            assert!(last.text().contains("[Cut answers, from the runtime:"));
        } else {
            assert_eq!(*last, AiMessageContent::Text(caller.into()));
        }
        assert_eq!(
            request.messages.iter().any(|m| {
                m.content
                    .text()
                    .contains("[The person cut you off during this answer")
            }),
            mode != "off"
        );
        assert_eq!(
            request
                .system_prompt
                .as_deref()
                .unwrap_or_default()
                .contains("playback marker"),
            mode == "brief"
        );
    }
    kit.close().await?;
    Ok(())
}
