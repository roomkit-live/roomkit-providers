pub(crate) use roomkit_providers_client::realtime::{Callbacks, Event, IN_CALLBACK};
use std::sync::Arc;
use tokio::sync::mpsc;

pub(super) async fn run(
    callbacks: &Callbacks,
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
                        callbacks.error(&connection.session, "connection_closed", &message);
                    }
                } else {
                    callbacks.fire(&connection.session, event).await;
                }
            }
        })
        .await;
}

// Both duplex protocols expose the same callback registry.
macro_rules! register_callbacks {
    () => {
        fn on_audio(&self, cb: roomkit_realtime::RealtimeAudioCallback) {
            lock(&self.callbacks.audio).push(cb);
        }
        fn on_transcription(&self, cb: roomkit_realtime::RealtimeTranscriptionCallback) {
            lock(&self.callbacks.transcription).push(cb);
        }
        fn on_speech_start(&self, cb: roomkit_realtime::RealtimeSpeechStartCallback) {
            lock(&self.callbacks.speech_start).push(cb);
        }
        fn on_speech_end(&self, cb: roomkit_realtime::RealtimeSpeechEndCallback) {
            lock(&self.callbacks.speech_end).push(cb);
        }
        fn on_response_start(&self, cb: roomkit_realtime::RealtimeResponseStartCallback) {
            lock(&self.callbacks.response_start).push(cb);
        }
        fn on_response_end(&self, cb: roomkit_realtime::RealtimeResponseEndCallback) {
            lock(&self.callbacks.response_end).push(cb);
        }
        fn on_usage(&self, cb: roomkit_realtime::RealtimeUsageCallback) {
            lock(&self.callbacks.usage).push(cb);
        }
        fn on_delegation(&self, cb: roomkit_realtime::RealtimeDelegationCallback) {
            lock(&self.callbacks.delegation).push(cb);
        }
        fn on_tool_call(&self, cb: roomkit_realtime::RealtimeToolCallCallback) {
            lock(&self.callbacks.tool_call).push(cb);
        }
        fn on_tool_call_cancelled(&self, cb: roomkit_realtime::RealtimeToolCallCancelledCallback) {
            lock(&self.callbacks.tool_call_cancelled).push(cb);
        }
        fn on_error(&self, cb: roomkit_realtime::RealtimeErrorCallback) {
            lock(&self.callbacks.error).push(cb);
        }
    };
}
pub(super) use register_callbacks;
