//! Exercise Jev's batched judgments through room delivery and streamed synthesis.
use super::{Assistant, Conversation, ReplyTiming, models::Models, playback};
use futures_util::TryStreamExt;
use roomkit::ChannelError;
use roomkit::model::ChannelType;
use roomkit_ai::{
    AiRole, MockAiProvider, MockAiProviderOptions, MockClassifier, MockClassifierOptions,
    classifiers::{Question, Script, ScriptedAnswer},
};
use std::sync::Arc;

fn model(reply: &str) -> MockAiProvider {
    MockAiProvider::new(MockAiProviderOptions {
        responses: vec![reply.into()],
        streaming: true,
        ..Default::default()
    })
}

fn judgment(complexity: &str, judgments: &[(&str, f64)]) -> Script {
    let script: Script = judgments
        .iter()
        .map(|(key, value)| ((*key).to_owned(), ScriptedAnswer::Number(*value)))
        .collect();
    script.insert("complexity", ScriptedAnswer::Text(complexity.into()));
    script
}

async fn speak(room: &Conversation, text: &str) -> Result<Option<String>, ChannelError> {
    let turn = room
        .start(text.into(), Arc::new(ReplyTiming::new()))
        .await?;
    let mut spoken = None;
    playback::deliver(room, &turn.handle, turn.text, |text| async {
        spoken = Some(text.try_collect::<Vec<_>>().await?.concat());
        Ok(())
    })
    .await?;
    Ok(spoken)
}

#[tokio::test]
async fn one_decision_per_turn_routes_speech_and_keeps_silent_context() -> Result<(), ChannelError>
{
    let classifier = MockClassifier::new(MockClassifierOptions {
        answers: vec![
            judgment("simple", &[("directness", 3.0)]),
            judgment("complex", &[("listen_request", 1.0)]),
            judgment("simple", &[]),
            judgment("complex", &[("directness", 3.0), ("asked_me", 1.0)]),
        ],
        ..Default::default()
    });
    let simple = model("Hello.");
    let complex = model("The train is quicker.");
    let instructions = "Use complex for any question about trains.";
    let room = Conversation::open(
        Assistant::<MockAiProvider>::Routed {
            models: Models {
                reasoning_effort: None,
                simple: Arc::new(simple.clone()),
                complex: Arc::new(complex.clone()),
            },
            instructions: instructions.into(),
            classifier: Arc::new(classifier.clone()),
        },
        ChannelType::VOICE,
    )
    .await?;
    let context = "The meeting is at the library.";
    super::text::turn(&room, "Hi Claude.".into()).await?;
    assert_eq!(speak(&room, "Listen for now.").await?, None);
    assert_eq!(speak(&room, context).await?, None);
    assert_eq!(
        speak(&room, "Claude, compare train and bus for the meeting.")
            .await?
            .as_deref(),
        Some("The train is quicker.")
    );
    room.close().await?;
    let calls = classifier.calls();
    assert_eq!(calls.len(), 4);
    assert!(
        calls.iter().all(
            |(_, batch)| matches!(batch.get("complexity"), Some(Question::Choice(q)) if q.instructions == instructions) && batch.get("directness").is_some()
        )
    );
    assert_eq!(simple.calls().len(), 1);
    let calls = complex.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].reasoning_effort.is_none());
    assert!(
        calls[0]
            .messages
            .iter()
            .any(|m| m.role == AiRole::User && m.text().contains(context))
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_judgment_after_a_complex_turn_uses_the_default_model() -> Result<(), ChannelError>
{
    let classifier = MockClassifier::new(MockClassifierOptions {
        answers: vec![
            judgment("complex", &[("directness", 3.0)]),
            judgment("unknown", &[]),
        ],
        ..Default::default()
    });
    let endpoint =
        shared::OpenAiEndpoint::Fake(shared::FakeOpenAi::start(&["Default answer."]).await?);
    let room = Conversation::open(
        Assistant::<MockAiProvider>::Routed {
            models: Models {
                reasoning_effort: None,
                simple: Arc::new(endpoint.provider()?),
                complex: Arc::new(model("Complex answer.")),
            },
            instructions: super::models::DEFAULT_INSTRUCTIONS.into(),
            classifier: Arc::new(classifier.clone()),
        },
        ChannelType::CLI,
    )
    .await?;
    assert_eq!(
        speak(&room, "Compare the plans.").await?.as_deref(),
        Some("Complex answer.")
    );
    assert_eq!(
        speak(&room, "Hello again.").await?.as_deref(),
        Some("Default answer.")
    );
    assert_eq!(classifier.calls().len(), 2);
    let requests = endpoint
        .fake()
        .ok_or("expected the local endpoint")?
        .requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].get("reasoning_effort").is_none());
    room.close().await
}
