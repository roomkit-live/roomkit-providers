use super::conversation::{Assistant, Ending, HANG_UP, Role};
use roomkit::voice::{
    AudioFrame, CaptureOptions, MockCaptureSource, VoiceSession, VoiceSessionState, WakeWord,
    WakeWordDetection, WakeWordDetector, WakeWordListener, WakeWordListenerOptions,
};
use roomkit_ai::{ToolError, ToolHandler, ToolResult};
use roomkit_realtime::{
    MockRealtimeProvider, MockRealtimeProviderOptions, MockRealtimeTransport,
    RealtimeToolArguments, RealtimeVoiceChannelOptions, SimulateTranscriptionOptions,
    TranscriptionRole,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

const QUIET: Duration = Duration::from_secs(12);

/// Hears the phrase in the first frame.
#[derive(Debug)]
struct AtOnce;
impl WakeWordDetector for AtOnce {
    fn name(&self) -> &'static str {
        "AtOnce"
    }
    fn process(
        &self,
        _: &AudioFrame,
        _: &str,
    ) -> Result<Option<WakeWordDetection>, roomkit::ChannelError> {
        Ok(Some(WakeWordDetection {
            phrase: "salut marcel".into(),
            confidence: None,
            elapsed_ms: 0.0,
        }))
    }
    fn reset(&self, _: &str) {}
}

async fn wake() -> WakeWord {
    let mic = Arc::new(MockCaptureSource::new(CaptureOptions::default()).unwrap());
    let listener = WakeWordListener::new(
        Arc::<MockCaptureSource>::clone(&mic),
        Arc::new(AtOnce),
        WakeWordListenerOptions::default(),
    );
    let wait = tokio::spawn(async move { listener.listen().await });
    tokio::task::yield_now().await;
    mic.feed(vec![0; mic.block_bytes()].into()).unwrap();
    wait.await.unwrap().unwrap()
}

struct Call {
    provider: Arc<MockRealtimeProvider>,
    session: Arc<VoiceSession>,
    ending: tokio::task::JoinHandle<(Ending, Duration)>,
}

async fn assistant(provider: &Arc<MockRealtimeProvider>, role: Role) -> Assistant {
    Assistant::new(
        Arc::<MockRealtimeProvider>::clone(provider),
        Arc::new(MockRealtimeTransport::new()),
        RealtimeVoiceChannelOptions {
            tool_timeout_seconds: Some(Duration::from_secs(30)),
            ..Default::default()
        },
        role,
    )
    .await
    .unwrap()
}

/// Open a call and report how it ended, and after how long.
async fn call(role: Role) -> Call {
    let provider = Arc::new(MockRealtimeProvider::new(
        MockRealtimeProviderOptions::default(),
    ));
    let wake = wake().await;
    let assistant = assistant(&provider, role).await;
    let sessions = assistant.sessions();
    let ending = tokio::spawn(async move {
        let start = Instant::now();
        let ending = assistant.converse(&wake, QUIET).await.unwrap();
        let lasted = start.elapsed();
        assistant.close().await.unwrap();
        (ending, lasted)
    });
    let session = loop {
        if let Some(session) = sessions().pop() {
            break session;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    Call {
        provider,
        session,
        ending,
    }
}

#[tokio::test(start_paused = true)]
async fn the_session_is_given_the_position_of_the_wake_word() {
    let call = call(Role::default()).await;
    let metadata = call.session.metadata.lock().unwrap().clone();
    assert!(metadata.contains_key("capture_since"));
    call.ending.abort();
}

/// As Ctrl-C does.
#[tokio::test(start_paused = true)]
async fn closing_the_assistant_ends_a_call_under_way() {
    let provider = Arc::new(MockRealtimeProvider::new(
        MockRealtimeProviderOptions::default(),
    ));
    let wake = wake().await;
    let assistant = assistant(&provider, Role::default()).await;
    let interrupted =
        tokio::time::timeout(Duration::from_secs(1), assistant.converse(&wake, QUIET)).await;
    assert!(interrupted.is_err(), "the call ended by itself");
    let session = assistant.sessions()().pop().unwrap();
    assert_eq!(session.state(), VoiceSessionState::Active);
    assistant.close().await.unwrap();
    assert_eq!(session.state(), VoiceSessionState::Ended);
}

#[tokio::test(start_paused = true)]
async fn silence_ends_a_call_after_the_last_words() {
    let call = call(Role::default()).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    call.provider
        .simulate_transcription(
            &call.session,
            "quelle heure",
            SimulateTranscriptionOptions {
                role: TranscriptionRole::User,
                is_final: false,
            },
        )
        .await
        .unwrap();
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::Quiet);
    assert!((20..22).contains(&lasted.as_secs()), "{lasted:?}");
}

#[tokio::test(start_paused = true)]
async fn the_model_hangs_up_when_its_goodbye_is_over() {
    let call = call(Role::default()).await;
    call.provider
        .simulate_tool_call(&call.session, "call-1", HANG_UP, None)
        .await
        .unwrap();
    call.provider
        .simulate_response_start(&call.session)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!call.ending.is_finished(), "the goodbye was cut");
    call.provider
        .simulate_response_end(&call.session)
        .await
        .unwrap();
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::HungUp);
    assert!(lasted < QUIET, "{lasted:?}");
}

#[tokio::test(start_paused = true)]
async fn a_caller_who_speaks_again_does_not_delay_the_end() {
    let call = call(Role::default()).await;
    call.provider
        .simulate_tool_call(&call.session, "call-1", HANG_UP, None)
        .await
        .unwrap();
    call.provider
        .simulate_response_start(&call.session)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!call.ending.is_finished(), "the goodbye was cut");
    hear(&call, 2, false).await;
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::HungUp);
    assert!(lasted < Duration::from_secs(3), "{lasted:?}");
}

/// A music player whose `search` is slow, and whose `play` works only where `device` is given.
fn player() -> Role {
    Role {
        tools: ["search", "play", "set_volume"]
            .map(|name| json!({"name": name, "parameters": {"type": "object"}}))
            .into(),
        tool_handler: Some(ToolHandler::new(|name, arguments| async move {
            if name == "search" {
                tokio::time::sleep(QUIET + Duration::from_secs(8)).await;
            }
            if name == "play" && !arguments.contains_key("device") {
                return Err(ToolError::failed("no active device"));
            }
            Ok(ToolResult::Text("ok".into()))
        })),
        ..Role::default()
    }
}

async fn tool(call: &Call, id: &str, name: &str, device: Option<&str>) {
    let device = device.map(|device| ("device".to_owned(), json!(device)));
    let arguments = Some(RealtimeToolArguments::Object(device.into_iter().collect()));
    call.provider
        .simulate_tool_call(&call.session, id, name, arguments)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
}

#[tokio::test(start_paused = true)]
async fn a_call_stays_open_after_a_request_until_nobody_has_spoken() {
    let call = call(player()).await;
    for (id, device) in [("1", None), ("2", Some("phone"))] {
        tokio::time::sleep(Duration::from_secs(9)).await;
        tool(&call, id, "play", device).await;
    }
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::Quiet);
    assert!((31..33).contains(&lasted.as_secs()), "{lasted:?}");
}

#[tokio::test(start_paused = true)]
async fn a_call_does_not_end_while_a_tool_works() {
    let call = call(player()).await;
    tool(&call, "1", "search", None).await;
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::Quiet);
    // The tool took 20 s, and the silence 12 s.
    assert!((32..34).contains(&lasted.as_secs()), "{lasted:?}");
}

/// Let the microphone hear words every two seconds, answered or not.
async fn hear(call: &Call, seconds: u64, answered: bool) {
    for _ in 0..seconds / 2 {
        for role in [TranscriptionRole::User, TranscriptionRole::Assistant] {
            if role == TranscriptionRole::User || answered {
                let words = SimulateTranscriptionOptions {
                    role,
                    is_final: false,
                };
                let _ended = call
                    .provider
                    .simulate_transcription(&call.session, "la la la", words)
                    .await;
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn lyrics_nobody_answers_do_not_keep_a_call_open() {
    let call = call(player()).await;
    hear(&call, 60, true).await;
    assert!(!call.ending.is_finished(), "a conversation was cut");
    hear(&call, 60, false).await;
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::Quiet);
    assert!((81..84).contains(&lasted.as_secs()), "{lasted:?}");
}
