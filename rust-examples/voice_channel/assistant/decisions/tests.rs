use super::*;
use roomkit::model::{ChannelId, ChannelType, EventSource, RoomEvent, RoomId, TextContent};
use roomkit_ai::speaking::{SpeakMode, SpeakTurn};
use roomkit_providers_llamacpp::{LlamaCppClassifier, LlamaCppConfig};

fn caller(text: &str) -> Result<SpeakTurn, ChannelError> {
    let event = RoomEvent::new(
        RoomId::new("headset-room")?,
        EventSource::new(ChannelId::new("voice")?, ChannelType::VOICE),
        TextContent::new(text),
    );
    let turn = SpeakTurn {
        channel_id: "assistant".into(),
        people: vec!["Caller".into()],
        ..SpeakTurn::new(event)
    };
    turn.speakers
        .insert(turn.event.snapshot().id.as_str(), "Caller".into());
    Ok(turn)
}

#[tokio::test]
#[ignore = "requires a local System One model in CLASSIFIER_MODEL"]
async fn one_caller_can_chat_listen_ask_once_and_resume() -> Result<(), ChannelError> {
    let model = LlamaCppClassifier::new(LlamaCppConfig::new(env::var("CLASSIFIER_MODEL")?))?;
    let policy = ClassifierSpeakPolicy::new(Arc::new(model), "Claude", headset::options())?;
    let mut recent = Vec::new();
    for (words, expected) in [
        ("Hello, how are you?", SpeakMode::Speak),
        ("Are you answering me?", SpeakMode::Speak),
        ("I'm just talking to myself.", SpeakMode::Silent),
        ("Paul, could you pass me the salt?", SpeakMode::Silent),
        (
            "Just listen for now. Stay quiet until I tell you otherwise.",
            SpeakMode::Silent,
        ),
        ("The meeting is in the library.", SpeakMode::Silent),
        ("Claude, where are we meeting?", SpeakMode::Speak),
        ("We also have a meeting on Friday.", SpeakMode::Silent),
        ("You can speak freely again from now on.", SpeakMode::Speak),
        ("Hello again, how are you?", SpeakMode::Speak),
    ] {
        let mut turn = caller(words)?;
        turn.recent.clone_from(&recent);
        let decision = policy.decide(&turn).await?;
        assert_eq!(decision.mode, expected, "{words}: {decision:?}");
        recent.push(turn.event);
    }
    Ok(())
}
