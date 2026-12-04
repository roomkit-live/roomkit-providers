//! Three final STT transcripts in one room. Only the direct question goes to synthesis.
use super::{
    assistant::Assistant, conversation::Conversation, output::Text, playback, timing::ReplyTiming,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use roomkit::model::ChannelType;
use roomkit::{
    ChannelError,
    voice::{TranscriptionResult, pipeline::DuplexTurns},
};
use roomkit_ai::{
    AiRole, ClassifierSpeakPolicy, ClassifierSpeakPolicyOptions, MockAiProvider,
    MockAiProviderOptions, MockClassifier, MockClassifierOptions,
    classifiers::{Script, ScriptedAnswer},
};
use std::sync::Arc;

const CONTEXT: &str = "The meeting is in the library.";
const QUESTION: &str = "Claude, where is the meeting?";
const REPLY: &str = "In the library.";

pub(super) async fn run() -> Result<(), ChannelError> {
    let classifier = MockClassifier::new(MockClassifierOptions {
        answers: vec![
            judgments(&[("listen_request", 1.0)]),
            Script::default(),
            judgments(&[("directness", 3.0), ("asked_me", 1.0)]),
        ],
        ..Default::default()
    });
    let policy = ClassifierSpeakPolicy::new(
        Arc::new(classifier),
        "Claude",
        ClassifierSpeakPolicyOptions::default(),
    )?;
    let model = MockAiProvider::new(MockAiProviderOptions {
        responses: vec![REPLY.into()],
        streaming: true,
        ..Default::default()
    });
    let room = Conversation::open(
        Assistant::Fixed(model.clone(), Some(Arc::new(policy))),
        ChannelType::VOICE,
    )
    .await?;
    let mut synthesized = Vec::new();
    println!("Offline demo | scripted STT, classifier, language model and speech output");
    let result = replay(&room, &mut synthesized).await;
    room.close().await?;
    result?;
    let calls = model.calls();
    let [call] = calls.as_slice() else {
        return Err("expected one model call for the direct question".into());
    };
    if ![CONTEXT, QUESTION].iter().all(|text| {
        call.messages
            .iter()
            .any(|m| m.role == AiRole::User && m.text().contains(*text))
    }) {
        return Err("the model did not receive both the earlier context and the question".into());
    }
    if synthesized != [REPLY] {
        return Err("expected synthesis only for the answer to the direct question".into());
    }
    println!("3 turns | 1 model call with the earlier context | 1 synthesis request");
    Ok(())
}

async fn replay(room: &Conversation, synthesized: &mut Vec<String>) -> Result<(), ChannelError> {
    let transcripts = ["Only listen for now.", CONTEXT, QUESTION];
    let results = transcripts.map(|text| {
        Ok(TranscriptionResult {
            is_final: true,
            is_speech_end: true,
            ..TranscriptionResult::new(text)
        })
    });
    let mut turns = DuplexTurns::new(stream::iter(results).boxed());
    while let Some(words) = turns.next_turn().await? {
        println!("You: {words}");
        let turn = room.start(words, Arc::new(ReplyTiming::new())).await?;
        playback::deliver(room, &turn.handle, turn.text, |text: Text<'static>| async {
            synthesized.push(text.try_collect::<Vec<_>>().await?.concat());
            Ok(())
        })
        .await?;
    }
    Ok(())
}

fn judgments(values: &[(&str, f64)]) -> Script {
    values
        .iter()
        .map(|(name, score)| ((*name).to_owned(), ScriptedAnswer::Number(*score)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_next_speak_decision_does_not_hide_an_empty_model_reply() -> Result<(), ChannelError>
    {
        let classifier = MockClassifier::new(MockClassifierOptions {
            answers: vec![
                judgments(&[("listen_request", 1.0)]),
                judgments(&[("directness", 3.0), ("asked_me", 1.0)]),
            ],
            ..Default::default()
        });
        let policy = ClassifierSpeakPolicy::new(
            Arc::new(classifier),
            "Claude",
            ClassifierSpeakPolicyOptions::default(),
        )?;
        let model = MockAiProvider::new(MockAiProviderOptions {
            responses: vec![String::new()],
            ..Default::default()
        });
        let room = Conversation::open(
            Assistant::Fixed(model, Some(Arc::new(policy))),
            ChannelType::VOICE,
        )
        .await?;
        for (words, silent) in [("Just listen.", true), (QUESTION, false)] {
            let turn = room
                .start(words.into(), Arc::new(ReplyTiming::new()))
                .await?;
            let result = playback::deliver(&room, &turn.handle, turn.text, |_| async {
                Err("unexpected synthesis".into())
            })
            .await;
            if silent {
                result?;
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "the assistant returned no spoken answer"
                );
            }
        }
        room.close().await
    }

    #[tokio::test]
    async fn silence_preserves_context_and_only_the_answer_reaches_synthesis() {
        tokio::time::timeout(std::time::Duration::from_secs(5), run())
            .await
            .expect("a silent turn must release the speech stream")
            .unwrap();
    }
}
