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
pub(super) struct Callbacks {
    pub(super) audio: Mutex<Vec<RealtimeAudioCallback>>,
    pub(super) transcription: Mutex<Vec<RealtimeTranscriptionCallback>>,
    pub(super) speech_start: Mutex<Vec<RealtimeSpeechStartCallback>>,
    pub(super) speech_end: Mutex<Vec<RealtimeSpeechEndCallback>>,
    pub(super) response_start: Mutex<Vec<RealtimeResponseStartCallback>>,
    pub(super) response_end: Mutex<Vec<RealtimeResponseEndCallback>>,
    pub(super) usage: Mutex<Vec<RealtimeUsageCallback>>,
    pub(super) delegation: Mutex<Vec<RealtimeDelegationCallback>>,
    pub(super) tool_call: Mutex<Vec<RealtimeToolCallCallback>>,
    pub(super) tool_call_cancelled: Mutex<Vec<RealtimeToolCallCancelledCallback>>,
    pub(super) error: Mutex<Vec<RealtimeErrorCallback>>,
}

pub(super) enum Event {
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

tokio::task_local! {pub(super) static IN_CALLBACK: ();}
impl Callbacks {
    pub(super) async fn run(
        &self,
        connection: Arc<super::connection::Connection>,
        mut events: mpsc::Receiver<Event>,
    ) {
        IN_CALLBACK
            .scope((), async {
                while let Some(event) = events.recv().await {
                    self.fire(&connection, event).await;
                }
            })
            .await;
    }
    async fn fire(&self, connection: &super::connection::Connection, event: Event) {
        let s = &connection.session;
        macro_rules! fire {
            ($field:ident $(, $arg:expr)*) => {{
                let callbacks = lock(&self.$field).clone();
                for callback in callbacks {
                    if callback(Arc::clone(s) $(, $arg)*).await.is_err() {
                        tracing::warn!(event = stringify!($field), "GPT-Live callback failed");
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
            Event::Ended(cause) => {
                if connection.end_once()
                    && let Some(message) = cause
                {
                    self.error(s, "connection_closed", &message);
                }
            }
        }
    }
    fn error(&self, session: &Arc<VoiceSession>, code: &str, message: &str) {
        let callbacks = lock(&self.error).clone();
        for callback in callbacks {
            callback(Arc::clone(session), code.into(), message.into());
        }
    }
}
