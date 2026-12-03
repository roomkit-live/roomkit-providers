use super::lock;
use bytes::Bytes;
use roomkit::{model::Metadata, voice::VoiceSession};
use roomkit_realtime::{
    DelegationTarget, RealtimeAudioCallback, RealtimeDelegationCallback, RealtimeErrorCallback,
    RealtimeResponseEndCallback, RealtimeResponseStartCallback, RealtimeSpeechEndCallback,
    RealtimeSpeechStartCallback, RealtimeToolArguments, RealtimeToolCallCallback,
    RealtimeToolCallCancelledCallback, RealtimeTranscriptionCallback, RealtimeUsageCallback,
    TranscriptionRole,
};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

#[derive(Default)]
pub(crate) struct Callbacks {
    pub(crate) audio: Mutex<Vec<RealtimeAudioCallback>>,
    pub(crate) transcription: Mutex<Vec<RealtimeTranscriptionCallback>>,
    pub(crate) speech_start: Mutex<Vec<RealtimeSpeechStartCallback>>,
    pub(crate) speech_end: Mutex<Vec<RealtimeSpeechEndCallback>>,
    pub(crate) response_start: Mutex<Vec<RealtimeResponseStartCallback>>,
    pub(crate) response_end: Mutex<Vec<RealtimeResponseEndCallback>>,
    pub(crate) usage: Mutex<Vec<RealtimeUsageCallback>>,
    pub(crate) delegation: Mutex<Vec<RealtimeDelegationCallback>>,
    pub(crate) tool_call: Mutex<Vec<RealtimeToolCallCallback>>,
    pub(crate) tool_call_cancelled: Mutex<Vec<RealtimeToolCallCancelledCallback>>,
    pub(crate) error: Mutex<Vec<RealtimeErrorCallback>>,
}

pub(crate) enum Event {
    Audio(Bytes),
    Transcript(TranscriptionRole, String, bool),
    Boundary(TranscriptionRole, bool),
    Usage(Metadata),
    Delegation(String, DelegationTarget),
    Tool(String, String, RealtimeToolArguments),
    Cancelled(Vec<String>),
    Error(String, String),
    Ended(Option<String>),
}

tokio::task_local! {pub(crate) static IN_CALLBACK: ();}
impl Callbacks {
    pub(super) async fn run(
        &self,
        connection: Arc<super::connection::Connection>,
        mut events: mpsc::Receiver<Event>,
    ) {
        IN_CALLBACK
            .scope((), async {
                while let Some(event) = events.recv().await {
                    if let Event::Ended(cause) = event {
                        if connection.end_once()
                            && let Some(message) = cause
                        {
                            self.error(&connection.session, "connection_closed", &message);
                        }
                    } else {
                        self.fire(&connection.session, event).await;
                    }
                }
            })
            .await;
    }
    pub(crate) async fn fire(&self, s: &Arc<VoiceSession>, event: Event) {
        self.fire_while(s, event, || true).await;
    }
    pub(crate) async fn fire_while(
        &self,
        s: &Arc<VoiceSession>,
        event: Event,
        active: impl Fn() -> bool,
    ) {
        macro_rules! fire {
            ($field:ident $(, $arg:expr)*) => {{
                let callbacks = lock(&self.$field).clone();
                for callback in callbacks {
                    if !active() { break; }
                    if callback(Arc::clone(s) $(, $arg)*).await.is_err() {
                        tracing::warn!(event = stringify!($field), "OpenAI voice callback failed");
                    }
                }
            }};
        }
        match event {
            Event::Audio(bytes) => fire!(audio, bytes.clone()),
            Event::Transcript(role, text, done) => fire!(transcription, text.clone(), role, done),
            Event::Boundary(TranscriptionRole::User, true) => fire!(speech_start),
            Event::Boundary(TranscriptionRole::User, false) => fire!(speech_end),
            Event::Boundary(TranscriptionRole::Assistant, true) => fire!(response_start),
            Event::Boundary(TranscriptionRole::Assistant, false) => fire!(response_end),
            Event::Usage(record) => fire!(usage, record.clone()),
            Event::Delegation(id, target) => fire!(delegation, id.clone(), target),
            Event::Tool(id, name, args) => fire!(tool_call, id.clone(), name.clone(), args.clone()),
            Event::Cancelled(ids) => fire!(tool_call_cancelled, ids.clone()),
            Event::Error(code, message) => self.error(s, &code, &message),
            Event::Ended(_) => unreachable!("lifecycle events are handled by the connection"),
        }
    }
    pub(crate) fn error(&self, session: &Arc<VoiceSession>, code: &str, message: &str) {
        let callbacks = lock(&self.error).clone();
        for callback in callbacks {
            callback(Arc::clone(session), code.into(), message.into());
        }
    }
}
