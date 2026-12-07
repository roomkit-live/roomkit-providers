use super::conversation::{Assistant, Ending, HANG_UP, Role};
use roomkit::voice::{
    AudioFrame, CaptureOptions, MockCaptureSource, VoiceSession, WakeWord, WakeWordDetection,
    WakeWordDetector, WakeWordListener, WakeWordListenerOptions,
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

/// Open a call and report how it ended, and after how long.
async fn call(role: Role) -> Call {
    let provider = Arc::new(MockRealtimeProvider::new(
        MockRealtimeProviderOptions::default(),
    ));
    let wake = wake().await;
    let assistant = Assistant::new(
        Arc::<MockRealtimeProvider>::clone(&provider),
        Arc::new(MockRealtimeTransport::new()),
        RealtimeVoiceChannelOptions::default(),
        role,
    )
    .await
    .unwrap();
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

/// A music player whose `play` works only where `device` is given.
fn player() -> Role {
    Role {
        tools: ["search", "play", "set_volume"]
            .map(|name| json!({"name": name, "parameters": {"type": "object"}}))
            .into(),
        tool_handler: Some(ToolHandler::new(|name, arguments| async move {
            if name == "play" && !arguments.contains_key("device") {
                return Err(ToolError::failed("no active device"));
            }
            Ok(ToolResult::Text("ok".into()))
        })),
        completing: &["play", "set_volume"],
        limit: Some(Duration::from_secs(60)),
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
async fn a_completed_request_ends_the_call_without_the_model_hanging_up() {
    let call = call(player()).await;
    tool(&call, "1", "search", None).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert!(!call.ending.is_finished(), "a search completes nothing");
    tool(&call, "2", "play", Some("phone")).await;
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::Done);
    assert!(lasted < Duration::from_secs(16), "{lasted:?}");
}

#[tokio::test(start_paused = true)]
async fn work_that_continues_postpones_the_end_and_a_failure_cancels_it() {
    let call = call(player()).await;
    tool(&call, "1", "set_volume", None).await;
    tool(&call, "2", "play", None).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert!(!call.ending.is_finished(), "the caller was not told");
    tool(&call, "3", "play", Some("phone")).await;
    assert_eq!(call.ending.await.unwrap().0, Ending::Done);
}

#[tokio::test(start_paused = true)]
async fn lyrics_heard_as_speech_cannot_keep_a_call_open() {
    let call = call(player()).await;
    while !call.ending.is_finished() {
        let words = SimulateTranscriptionOptions {
            role: TranscriptionRole::User,
            is_final: false,
        };
        let _ended = call
            .provider
            .simulate_transcription(&call.session, "la la la", words)
            .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let (ending, lasted) = call.ending.await.unwrap();
    assert_eq!(ending, Ending::TooLong);
    assert!((60..63).contains(&lasted.as_secs()), "{lasted:?}");
}
