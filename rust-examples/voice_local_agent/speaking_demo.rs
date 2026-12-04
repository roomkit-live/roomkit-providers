//! Three final STT transcripts in one room. Only the direct question goes to synthesis.
use super::assistant::Assistant;
#[cfg(test)]
use super::{conversation::Conversation, playback, timing::ReplyTiming};
use futures_util::stream::BoxStream;
use futures_util::{StreamExt, TryStreamExt, stream};
#[cfg(test)]
use roomkit::model::ChannelType;
use roomkit::model::{AudioContent, ChannelId, ParticipantId, RoomId};
use roomkit::{
    AttachChannelOptions, ChannelError, RoomKit, RoomKitOptions, VoiceChannel, VoiceChannelOptions,
    framework_aware,
    voice::{
        AudioChunk, SttAudio, SttProvider, TranscriptionResult, TtsContext, TtsProvider,
        VoiceFuture, VoiceSession, VoiceSessionOptions,
    },
};
use roomkit_ai::{
    AiRole, ClassifierSpeakPolicy, ClassifierSpeakPolicyOptions, MockAiProvider,
    MockAiProviderOptions, MockClassifier, MockClassifierOptions,
    classifiers::{Script, ScriptedAnswer},
};
use roomkit_realtime::MockRealtimeTransport;
use std::sync::{Arc, Mutex, PoisonError};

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
    println!("Offline demo | scripted STT, classifier, language model and speech output");
    let synthesized = replay(Assistant::Fixed(model.clone(), Some(Arc::new(policy)))).await?;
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

struct Recognizer;
impl SttProvider for Recognizer {
    fn supports_streaming(&self) -> bool {
        true
    }
    fn transcribe<'a>(
        &'a self,
        _: SttAudio,
        _: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        unreachable!()
    }
    fn transcribe_stream<'a>(
        &'a self,
        audio: BoxStream<'a, Result<AudioChunk, ChannelError>>,
        _: Option<&'a str>,
    ) -> BoxStream<'a, Result<TranscriptionResult, ChannelError>> {
        audio
            .and_then(|chunk| async move {
                Ok(TranscriptionResult::new(String::from_utf8(
                    chunk.data.to_vec(),
                )?))
            })
            .boxed()
    }
}
#[derive(Default)]
struct Speech(Mutex<Vec<String>>);
impl TtsProvider for Speech {
    fn supports_streaming_input(&self) -> bool {
        true
    }
    fn synthesize<'a>(&'a self, _: &'a str, _: Option<&'a str>) -> VoiceFuture<'a, AudioContent> {
        unreachable!()
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        stream::once(async move {
            let answer = text.try_collect::<Vec<_>>().await?.concat();
            println!("Assistant: {answer}");
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(answer);
            Ok(AudioChunk::new(vec![0, 0].into()))
        })
        .boxed()
    }
}
async fn replay(assistant: Assistant<MockAiProvider>) -> Result<Vec<String>, ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let (fault, failure) = tokio::sync::watch::channel(None);
    super::diagnostics::Diagnostics::monitor_answer(&kit, fault)?;
    let id = ChannelId::new("phone")?;
    let ai = ChannelId::new("claude")?;
    let room = RoomId::new("demo")?;
    let speech = Arc::new(Speech::default());
    let voice = VoiceChannel::new(
        id.clone(),
        VoiceChannelOptions {
            stt: Some(Arc::new(Recognizer)),
            tts: Some(Arc::<Speech>::clone(&speech)),
            backend: Some(Arc::new(MockRealtimeTransport::new())),
            enable_barge_in: false,
            ..Default::default()
        },
    )?;
    kit.register_channel(framework_aware(voice.clone()))?;
    assistant.register(&kit, &ai)?;
    kit.create_room(roomkit::CreateRoomOptions {
        room_id: Some(room.clone()),
        ..Default::default()
    })
    .await?;
    kit.attach_channel(&room, &ai, AttachChannelOptions::default())
        .await?;
    let binding = kit
        .attach_channel(&room, &id, AttachChannelOptions::default())
        .await?;
    let session = Arc::new(VoiceSession::new(
        "demo".into(),
        room.clone(),
        ParticipantId::new("listener")?,
        id,
        VoiceSessionOptions::default(),
    ));
    let input = voice.bind_session(session, &room, binding)?;
    for words in ["Only listen for now.", CONTEXT, QUESTION] {
        println!("You: {words}");
        input
            .feed_audio(AudioChunk::new(words.as_bytes().into()))
            .await?;
    }
    input.finish_input();
    input.wait().await?;
    kit.close().await?;
    if let Some(error) = *failure.borrow() {
        return Err(error.into());
    }
    Ok(std::mem::take(
        &mut *speech.0.lock().unwrap_or_else(PoisonError::into_inner),
    ))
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
    async fn a_voice_session_reports_an_empty_generated_answer() {
        let model = MockAiProvider::new(MockAiProviderOptions {
            responses: vec![String::new(); 3],
            streaming: true,
            ..Default::default()
        });
        let result = replay(Assistant::Fixed(model, None)).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "the assistant returned no spoken answer"
        );
    }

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
