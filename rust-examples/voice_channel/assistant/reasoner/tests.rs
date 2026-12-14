//! Exercise two turns on the same open headset while the worker is still busy.
mod parallel;

use super::*;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, HookOptions, HookTrigger, RoomKitOptions,
    VoiceChannel, VoiceChannelOptions, framework_aware,
    model::{AudioContent, HookResult, ParticipantId, RoomContext, hook::AllowOptions},
    voice::{
        AudioChunk, SttAudio, SttProvider, TranscriptionResult, TtsContext, TtsProvider,
        VoiceChannelSession, VoiceFuture, VoiceSession, VoiceSessionOptions,
    },
};
use roomkit_ai::{
    AiChannel, AiGenerationEvent, AiResponse, AiToolCall, FinishReason, MockAiProvider,
    MockAiProviderOptions,
};
use roomkit_realtime::MockRealtimeTransport;
use tokio::sync::{Notify, mpsc};

struct FrameStt;
impl SttProvider for FrameStt {
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn keeps_stream_across_turns(&self) -> bool {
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
        // RoomKit keeps this stream paced with silent PCM between utterances.
        // Only the caller's synthetic frames carry UTF-8 transcripts.
        audio
            .try_filter(|frame| futures_util::future::ready(frame.data.iter().any(|&b| b != 0)))
            .map_ok(|frame| TranscriptionResult {
                is_speech_end: true,
                ..TranscriptionResult::new(String::from_utf8(frame.data.to_vec()).unwrap())
            })
            .boxed()
    }
}

struct TestSpeech {
    spoken: mpsc::UnboundedSender<String>,
    finish_second: Arc<Notify>,
}
impl TtsProvider for TestSpeech {
    fn supports_streaming_input(&self) -> bool {
        true
    }
    fn synthesize_stream_input<'a>(
        &'a self,
        text: BoxStream<'a, Result<String, ChannelError>>,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        stream::once(async move {
            let words = text.try_collect::<Vec<_>>().await?.concat();
            self.clip(&words).await
        })
        .boxed()
    }
    fn synthesize<'a>(&'a self, _: &'a str, _: Option<&'a str>) -> VoiceFuture<'a, AudioContent> {
        unreachable!()
    }
    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        _: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> BoxStream<'a, Result<AudioChunk, ChannelError>> {
        stream::once(self.clip(text)).boxed()
    }
}
impl TestSpeech {
    async fn clip(&self, text: &str) -> Result<AudioChunk, ChannelError> {
        self.spoken.send(text.to_owned())?;
        if text == "Four." {
            self.finish_second.notified().await;
        }
        Ok(AudioChunk::new(text.as_bytes().to_vec().into()))
    }
}

struct Headset {
    room: roomkit::model::RoomId,
    input: VoiceChannelSession,
    spoken: mpsc::UnboundedReceiver<String>,
    finish_second: Arc<Notify>,
    speaker: Arc<MockRealtimeTransport>,
}

impl Headset {
    async fn attach(kit: &RoomKit, assistant: &ChannelId) -> Result<Self, ChannelError> {
        let id = ChannelId::new("voice")?;
        let (spoken, read) = mpsc::unbounded_channel();
        let finish_second = Arc::new(Notify::new());
        let speaker = Arc::new(MockRealtimeTransport::new());
        let voice = VoiceChannel::new(
            id.clone(),
            VoiceChannelOptions {
                stt: Some(Arc::new(FrameStt)),
                tts: Some(Arc::new(TestSpeech {
                    spoken,
                    finish_second: Arc::clone(&finish_second),
                })),
                backend: Some(Arc::<MockRealtimeTransport>::clone(&speaker)),
                ..Default::default()
            },
        )?;
        kit.register_channel(framework_aware(voice.clone()))?;
        let room = kit.create_room(CreateRoomOptions::default()).await?.id;
        kit.attach_channel(&room, assistant, AttachChannelOptions::default())
            .await?;
        let binding = kit
            .attach_channel(&room, &id, AttachChannelOptions::default())
            .await?;
        let session = Arc::new(VoiceSession::new(
            "headset".into(),
            room.clone(),
            ParticipantId::new("caller")?,
            id,
            VoiceSessionOptions::default(),
        ));
        let input = voice.bind_session(session, &room, binding)?;
        Ok(Self {
            room,
            input,
            spoken: read,
            finish_second,
            speaker,
        })
    }
    async fn say(&self, words: &'static str) -> Result<(), ChannelError> {
        self.input.feed_audio(AudioChunk::new(words.into())).await
    }
}

fn delegation(id: &str, task: &str) -> AiResponse {
    let mut call = AiToolCall::new(id, "delegate_task");
    call.arguments =
        serde_json::from_value(serde_json::json!({"agent":"reasoner", "task":task})).unwrap();
    AiResponse {
        finish_reason: Some(FinishReason::ToolCalls),
        tool_calls: vec![call],
        ..AiResponse::new("")
    }
}

fn front_model() -> MockAiProvider {
    MockAiProvider::new(MockAiProviderOptions {
        ai_responses: Some(vec![
            delegation("weather-task", "Look up the weather."),
            AiResponse::new("Checking."),
            AiResponse::new("Four."),
            AiResponse::new("Snow today."),
        ]),
        streaming: true,
        ..Default::default()
    })
}

#[tokio::test(start_paused = true)]
async fn a_second_voice_turn_finishes_before_the_background_result_plays()
-> Result<(), ChannelError> {
    tokio::time::timeout(Duration::from_secs(8), conversation()).await?
}

#[derive(Default)]
struct WorkerSignals {
    busy: Notify,
    finish: Notify,
    completed: Notify,
}
fn worker_signals(kit: &RoomKit, worker: ChannelId) -> Result<Arc<WorkerSignals>, ChannelError> {
    let signals = Arc::new(WorkerSignals::default());
    let gate = Arc::clone(&signals);
    kit.hook(
        HookTrigger::BeforeAiGeneration,
        move |_: AiGenerationEvent, _: RoomContext| {
            let gate = Arc::clone(&gate);
            async move {
                gate.busy.notify_one();
                gate.finish.notified().await;
                HookResult::allow(AllowOptions::default())
            }
        },
        HookOptions {
            channel_ids: Some([worker].into()),
            ..Default::default()
        },
    )?;

    let done = Arc::clone(&signals);
    kit.hook(
        HookTrigger::OnTaskCompleted,
        move |_: RoomEvent, _: RoomContext| {
            done.completed.notify_one();
            std::future::ready(())
        },
        HookOptions {
            execution: HookExecution::Async,
            ..Default::default()
        },
    )?;
    Ok(signals)
}

async fn conversation() -> Result<(), ChannelError> {
    let kit = RoomKit::new(RoomKitOptions::default());
    let assistant = ChannelId::new("assistant")?;
    let worker = ChannelId::new("reasoner")?;
    let model = front_model();
    kit.register_channel(AiChannel::new(
        assistant.clone(),
        model.clone(),
        AiChannelOptions::default(),
    )?)?;
    let research = MockAiProvider::new(MockAiProviderOptions {
        responses: vec!["Snow in Quebec City.".into()],
        ..Default::default()
    });
    kit.register_channel(AiChannel::new(
        worker.clone(),
        research,
        AiChannelOptions::default(),
    )?)?;
    context::install(&kit, &assistant)?;
    connect(&kit, assistant.clone(), &worker, true)?;
    let worker = worker_signals(&kit, worker)?;
    let mut headset = Headset::attach(&kit, &assistant).await?;
    headset.say("Check the weather.").await?;
    worker.busy.notified().await;
    assert_eq!(headset.spoken.recv().await.as_deref(), Some("Checking."));
    headset.say("So,").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(model.calls().len(), 2, "a filler started a new generation");
    headset.say("What is two plus two?").await?;
    assert_eq!(headset.spoken.recv().await.as_deref(), Some("Four."));
    worker.finish.notify_one();
    worker.completed.notified().await;
    // Let the hand-back reach its delivery strategy while the second utterance owns the speaker.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let timeline = kit
        .get_timeline(&headset.room, roomkit::GetTimelineOptions::default())
        .await?;
    assert!(!timeline.iter().any(|e| matches!(&e.content, roomkit::model::EventContent::Text(t) if t.body.contains("<worker_output>"))),
        "the specialist's result was published during playback");
    headset.finish_second.notify_one();
    assert_eq!(headset.spoken.recv().await.as_deref(), Some("Snow today."));
    headset.input.finish_input();
    headset.input.wait().await?;
    kit.close().await?;
    let pcm: Vec<u8> = headset
        .speaker
        .sent_audio()
        .into_iter()
        .flat_map(|(_, bytes)| bytes.to_vec())
        .collect();
    assert_eq!(pcm, b"Checking.Four.Snow today.");
    let calls = model.calls();
    assert!(
        calls[1]
            .messages
            .iter()
            .any(|m| m.role == roomkit_ai::AiRole::Tool)
    );
    assert!(calls[1].tools.iter().all(|t| t.name != "delegate_task"));
    let second = &calls[2];
    let receipts: Vec<_> = second
        .messages
        .iter()
        .flat_map(|m| m.tool_results())
        .collect();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].as_text(), "Lookup accepted.");
    assert!(
        second
            .messages
            .last()
            .unwrap()
            .content
            .text()
            .eq("What is two plus two?")
    );
    assert!(second.tools.iter().any(|tool| tool.name == "delegate_task"));
    let handback = calls.last().unwrap();
    assert_eq!(
        handback.messages.len(),
        1,
        "only the returning task should be announced"
    );
    assert!(
        !handback
            .tools
            .iter()
            .any(|tool| tool.name == "delegate_task")
    );
    assert!(
        handback
            .messages
            .iter()
            .any(|m| m.content.text().contains("Snow in Quebec City."))
    );
    Ok(())
}
