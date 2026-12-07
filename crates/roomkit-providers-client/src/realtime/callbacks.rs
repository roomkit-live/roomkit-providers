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

/// A replaceable microphone caption. An empty snapshot clears the provisional text.
pub type InputPreviewCallback = Arc<dyn Fn(&VoiceSession, &str) + Send + Sync>;

#[derive(Default)]
pub struct Callbacks {
    pub input_preview: Mutex<Vec<InputPreviewCallback>>,
    pub audio: Mutex<Vec<RealtimeAudioCallback>>,
    pub transcription: Mutex<Vec<RealtimeTranscriptionCallback>>,
    pub speech_start: Mutex<Vec<RealtimeSpeechStartCallback>>,
    pub speech_end: Mutex<Vec<RealtimeSpeechEndCallback>>,
    pub response_start: Mutex<Vec<RealtimeResponseStartCallback>>,
    pub response_end: Mutex<Vec<RealtimeResponseEndCallback>>,
    pub usage: Mutex<Vec<RealtimeUsageCallback>>,
    pub delegation: Mutex<Vec<RealtimeDelegationCallback>>,
    pub tool_call: Mutex<Vec<RealtimeToolCallCallback>>,
    pub tool_call_cancelled: Mutex<Vec<RealtimeToolCallCancelledCallback>>,
    pub error: Mutex<Vec<RealtimeErrorCallback>>,
}

#[derive(Debug)]
pub enum Event {
    InputPreview(String),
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

tokio::task_local! {pub static IN_CALLBACK: ();}
impl Callbacks {
    pub async fn fire(&self, s: &Arc<VoiceSession>, event: Event) {
        self.fire_while(s, event, || true).await;
    }
    pub async fn fire_while(&self, s: &Arc<VoiceSession>, event: Event, active: impl Fn() -> bool) {
        macro_rules! fire {
            ($field:ident $(, $arg:expr)*) => {{
                let callbacks = lock(&self.$field).clone();
                for callback in callbacks {
                    if !active() { break; }
                    if callback(Arc::clone(s) $(, $arg)*).await.is_err() {
                        tracing::warn!(event = stringify!($field), "voice callback failed");
                    }
                }
            }};
        }
        match event {
            Event::InputPreview(text) => {
                let callbacks = lock(&self.input_preview).clone();
                for callback in callbacks {
                    if !active() {
                        break;
                    }
                    callback(s, &text);
                }
            }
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
    pub fn error(&self, session: &Arc<VoiceSession>, code: &str, message: &str) {
        let callbacks = lock(&self.error).clone();
        for callback in callbacks {
            callback(Arc::clone(session), code.into(), message.into());
        }
    }
}

impl std::fmt::Debug for Callbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Callbacks").finish_non_exhaustive()
    }
}
