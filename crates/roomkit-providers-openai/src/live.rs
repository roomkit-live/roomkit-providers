//! Full-duplex GPT-Live sessions with hosted or application reasoning.
mod append;
mod audio;
pub(crate) mod callbacks;
mod calls;
mod catalog;
mod config;
pub(crate) use config::format_tools;
mod connection;
mod events;
mod policy;
mod reconfigure;
mod socket;
mod webrtc;

use bytes::Bytes;
use callbacks::Callbacks;
pub use config::{HostedReasoning, IntegratorReasoning, LiveReasoning, OpenAiLiveConfig};
use connection::Connection;
pub use policy::LiveDelegationPolicy;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceSession},
};
use roomkit_ai::ToolResultPart;
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
    VoiceInjectionResult, placed_intent,
};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::Ordering},
};
use tokio::sync::oneshot;

type Result<T> = std::result::Result<T, ChannelError>;
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
type Connections = Mutex<HashMap<String, Arc<Connection>>>;

/// One independent WebSocket per voice session, speaking the GPT-Live protocol.
pub struct OpenAILiveProvider {
    config: Arc<OpenAiLiveConfig<LiveReasoning>>,
    connections: Arc<Connections>,
    callbacks: Arc<Callbacks>,
}
impl std::fmt::Debug for OpenAILiveProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAILiveProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}
impl OpenAILiveProvider {
    /// Construct a provider without opening a network connection.
    ///
    /// # Errors
    /// A zero turn gap cannot distinguish consecutive turns.
    pub fn new(config: OpenAiLiveConfig<impl Into<LiveReasoning>>) -> Result<Self> {
        let config = config.into_mode();
        if config.turn_gap.is_zero() {
            return Err("turn_gap must be positive".into());
        }
        let now = std::time::Instant::now();
        if now.checked_add(config.turn_gap).is_none()
            || now.checked_add(config.close_timeout).is_none()
        {
            return Err("GPT-Live timing exceeds the clock range".into());
        }
        Ok(Self {
            config: Arc::new(config),
            connections: Arc::default(),
            callbacks: Arc::default(),
        })
    }
    /// Whether the current assistant turn is open.
    pub fn is_responding(&self, session_id: &str) -> bool {
        lock(&self.connections)
            .get(session_id)
            .is_some_and(|c| c.active() && c.responding.load(Ordering::Acquire))
    }
    fn connection(&self, s: &VoiceSession) -> Option<Arc<Connection>> {
        lock(&self.connections)
            .get(&s.id)
            .filter(|c| !*c.close.borrow() && std::ptr::eq(c.session.as_ref(), s))
            .cloned()
    }
    async fn register(&self, connection: &Arc<Connection>) {
        loop {
            let old = {
                let mut map = lock(&self.connections);
                if let Some(old) = map
                    .get(&connection.session.id)
                    .filter(|c| !*c.close.borrow())
                {
                    Arc::clone(old)
                } else {
                    map.insert(connection.session.id.clone(), Arc::clone(connection));
                    break;
                }
            };
            old.stop().await;
            old.end_once();
            let mut map = lock(&self.connections);
            if map
                .get(&connection.session.id)
                .is_some_and(|current| Arc::ptr_eq(current, &old))
            {
                map.remove(&connection.session.id);
            }
            if Arc::ptr_eq(&old.session, &connection.session) {
                connection.session.renegotiate();
            }
        }
    }
    async fn open(&self, s: Arc<VoiceSession>, o: &ConnectOptions) -> Result<()> {
        let format = audio::Format::new(o)?;
        let start = self.config.start(o, format)?;
        let c = Arc::new(Connection::new(
            s,
            Arc::downgrade(&self.connections),
            format,
            o.clone(),
            self.config
                .delegation
                .hosted()
                .map(|b| b.model.clone())
                .unwrap_or_default(),
        ));
        self.register(&c).await;
        let callbacks = Arc::clone(&self.callbacks);
        let config = Arc::clone(&self.config);
        let (started, ready) = oneshot::channel();
        let running = Arc::clone(&c);
        tokio::spawn(async move {
            running.serve(&config, start, callbacks, started).await;
        });
        let mut guard = Opening(Some(c));
        let result = ready.await?;
        if result.is_err()
            && let Some(connection) = &guard.0
        {
            connection.stop().await;
        }
        guard.0 = None;
        result
    }
}
struct Opening(Option<Arc<Connection>>);
impl Drop for Opening {
    fn drop(&mut self) {
        if let Some(c) = &self.0 {
            c.request_close();
            c.detach();
        }
    }
}
impl Drop for OpenAILiveProvider {
    fn drop(&mut self) {
        for c in lock(&self.connections).values() {
            c.request_close();
        }
    }
}
impl RealtimeVoiceProvider for OpenAILiveProvider {
    fn available_models() -> Vec<roomkit_ai::ModelInfo> {
        Self::available_models()
    }

    fn available_voices() -> Vec<roomkit::voice::VoiceInfo> {
        Self::available_voices()
    }

    fn name(&self) -> &'static str {
        "OpenAILiveProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    fn full_duplex(&self) -> bool {
        true
    }
    /// An event the application reports is information, which the wire
    /// takes as a commentary append the model relays in its own words, or a
    /// thinking append when silent (RFC §12.4.1): never the instructions,
    /// which last.
    fn event_role(&self) -> &'static str {
        "user"
    }
    fn supports_integrator_delegation(&self) -> bool {
        matches!(self.config.delegation, LiveReasoning::Integrator(_))
    }
    /// In hosted mode, the backend model reads the images of a tool's result
    /// in its function output; an integrator's backend reads its results
    /// through its own channel.
    fn supports_tool_result_images(&self) -> bool {
        matches!(self.config.delegation, LiveReasoning::Hosted(_))
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(self.open(s, o))
    }
    fn disconnect<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connection(s) {
                c.stop().await;
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let connections: Vec<_> = lock(&self.connections).values().cloned().collect();
            futures_util::future::join_all(connections.iter().map(|c| c.stop())).await;
            Ok(())
        })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connection(s).filter(|c| c.active()) {
                let encoded = c.format.encode(&audio)?;
                if !encoded.is_empty() {
                    c.send(json!({"type":"session.input_audio.append","audio":encoded}))
                        .await?;
                }
            }
            Ok(())
        })
    }
    fn inject_text<'a>(
        &'a self,
        s: &'a VoiceSession,
        text: &'a str,
        o: &'a InjectTextOptions,
    ) -> VoiceFuture<'a, Option<VoiceInjectionResult>> {
        Box::pin(async move {
            let Some(c) = self.connection(s).filter(|c| c.active()) else {
                return Ok(Some(unsent("voice_not_connected", true)));
            };
            if roomkit_core::rules::transcript::is_blank(text) {
                return Ok(Some(unsent("voice_empty_input", false)));
            }
            let instruction;
            // An event's place (RFC §12.4): a commentary append, a thinking
            // append when silent, never the instructions.
            let (kind, content) = match (placed_intent(self, &o.role), o.silent) {
                ("assistant", false) => {
                    instruction = format!(
                        "Say this to the user now, as your next words, then listen: {}",
                        roomkit_core::rules::transcript::quoted(text, 2000)
                    );
                    ("session.instructions.append", instruction.as_str())
                }
                ("system", _) => ("session.instructions.append", text),
                (_, true) => ("session.thinking.append", text),
                (_, false) => ("session.commentary.append", text),
            };
            let status = if append::send(&c, kind, append::Context::Injection, content)
                .await
                .is_ok()
            {
                InjectionStatus::Sent
            } else {
                InjectionStatus::Unknown
            };
            Ok(Some(VoiceInjectionResult::new(status)))
        })
    }
    fn interrupt<'a>(&'a self, _s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn submit_delegation_output<'a>(
        &'a self,
        session: &'a VoiceSession,
        delegation_id: &'a str,
        text: &'a str,
        spoken: bool,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connection(session) {
                let kind = if spoken {
                    "session.commentary.append"
                } else {
                    "session.thinking.append"
                };
                append::send(&c, kind, append::Context::Delegation(delegation_id), text).await?;
            }
            Ok(())
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connection(s).filter(|c| c.active()) {
                c.result(id, json!(result)).await?;
            }
            Ok(())
        })
    }
    /// A result of text and images as the backend's function output: the
    /// Responses API takes `input_text` and `input_image` parts there (RFC
    /// §12.4; verified against the live API, 2026-12-09).
    fn submit_tool_parts<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        parts: &'a [ToolResultPart],
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connection(s).filter(|c| c.active()) {
                c.result(id, function_output_parts(parts)).await?;
            }
            Ok(())
        })
    }
    fn reconfigure<'a>(
        &'a self,
        s: Arc<VoiceSession>,
        o: &'a ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(self.configure(s, o))
    }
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
}
fn unsent(reason: &str, retryable: bool) -> VoiceInjectionResult {
    VoiceInjectionResult {
        status: InjectionStatus::NotSent,
        reason: Some(reason.into()),
        retryable,
    }
}

/// A tool's parts as a Responses API function output: an `input_text` or an
/// `input_image` each, in order.
fn function_output_parts(parts: &[ToolResultPart]) -> serde_json::Value {
    parts
        .iter()
        .map(|part| match part {
            ToolResultPart::Text(text) => json!({"type": "input_text", "text": text.text}),
            ToolResultPart::Image(image) => json!({"type": "input_image", "image_url": image.url}),
        })
        .collect()
}
