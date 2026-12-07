//! Gemini 4 Live speech-to-speech sessions on the Gemini Developer API.
mod captions;
mod config;
mod turn;
mod wire;

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
pub use config::GeminiLiveConfig;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceSession},
};
use roomkit_providers_client::realtime::{Callbacks, Sessions};
use roomkit_realtime::{
    ConnectOptions, InjectImageOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    ReconfigureOptions, VoiceInjectionResult,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use wire::{Action, Wire};

type Result<T> = std::result::Result<T, ChannelError>;
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A Gemini Live provider with an independent WebSocket per voice session.
pub struct GeminiLiveProvider {
    config: Arc<GeminiLiveConfig>,
    sessions: Sessions<Action, u32>,
    callbacks: Arc<Callbacks>,
}

impl GeminiLiveProvider {
    /// Configure a provider. The WebSocket opens when a session connects.
    ///
    /// # Errors
    /// Returns an error for missing credentials, model or an invalid endpoint.
    pub fn new(config: GeminiLiveConfig) -> Result<Self> {
        config.url()?;
        Ok(Self {
            config: Arc::new(config),
            sessions: Sessions::default(),
            callbacks: Arc::default(),
        })
    }

    /// Observe speculative user text. Each update replaces the previous preview.
    pub fn on_input_preview(&self, cb: roomkit_providers_client::realtime::InputPreviewCallback) {
        lock(&self.callbacks.input_preview).push(cb);
    }

    async fn tool_result(
        &self,
        session: &VoiceSession,
        id: &str,
        result: &str,
        is_error: bool,
    ) -> Result<()> {
        if let Some(c) = self.sessions.get(session) {
            c.command(Action::ToolResult {
                id: id.into(),
                text: result.into(),
                is_error,
            })
            .await?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for GeminiLiveProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiLiveProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn client_turn(role: &str, parts: &[Value], silent: bool) -> Action {
    Action::Send(
        json!({"clientContent":{"turns":[{"role":role,"parts":parts}], "turnComplete":!silent}}),
    )
}

impl RealtimeVoiceProvider for GeminiLiveProvider {
    fn name(&self) -> &'static str {
        "GeminiLiveProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }

    fn connect<'a>(
        &'a self,
        session: Arc<VoiceSession>,
        options: &'a ConnectOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let setup = self.config.setup(options)?;
            let history = options
                .provider_config
                .as_ref()
                .and_then(|config| config.get("history"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|message| {
                    let role = match message.get("role")?.as_str()? {
                        "assistant" => "model",
                        "user" => "user",
                        _ => return None,
                    };
                    let text = message.get("text")?.as_str()?.trim();
                    (!text.is_empty()).then(|| json!({"role":role,"parts":[{"text":text}]}))
                })
                .collect::<Vec<_>>();
            let config = Arc::clone(&self.config);
            self.sessions
                .start(
                    session,
                    options.input_sample_rate,
                    Arc::clone(&self.callbacks),
                    async move { wire::open(&config, &setup, &history).await },
                    Wire::new(Arc::clone(&self.config)),
                )
                .await
        })
    }

    fn send_audio<'a>(&'a self, session: &'a VoiceSession, pcm: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(session) {
                if !pcm.len().is_multiple_of(2) {
                    return Err("incomplete PCM16 sample".into());
                }
                c.command(Action::Audio(json!({"realtimeInput":{"audio":{
                    "mimeType":format!("audio/pcm;rate={}",c.settings),"data":STANDARD.encode(pcm)
                }}})))
                .await?;
            }
            Ok(())
        })
    }

    fn inject_text<'a>(
        &'a self,
        session: &'a VoiceSession,
        text: &'a str,
        options: &'a InjectTextOptions,
    ) -> VoiceFuture<'a, Option<VoiceInjectionResult>> {
        Box::pin(async move {
            let Some(c) = self.sessions.get(session) else {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("voice_not_connected".into()),
                    retryable: true,
                }));
            };
            if text.trim().is_empty() {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("voice_empty_text".into()),
                    retryable: false,
                }));
            }
            let (role, text) = match options.role.as_str() {
                "model" => ("model", text.to_owned()),
                "assistant" if options.silent => ("model", text.to_owned()),
                "assistant" => (
                    "user",
                    format!(
                        "Say this to the user now: {}",
                        roomkit_core::rules::transcript::quoted(text, 2000)
                    ),
                ),
                _ => ("user", text.to_owned()),
            };
            c.command(client_turn(role, &[json!({"text":text})], options.silent))
                .await?;
            Ok(Some(VoiceInjectionResult::new(InjectionStatus::Sent)))
        })
    }

    fn inject_image<'a>(
        &'a self,
        session: &'a VoiceSession,
        image: Bytes,
        options: &'a InjectImageOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if image.is_empty() || !matches!(options.mime_type.as_str(), "image/jpeg" | "image/png")
            {
                return Err("Gemini Live image input requires JPEG or PNG data".into());
            }
            if let Some(c) = self.sessions.get(session) {
                let mut parts = Vec::new();
                if !options.prompt.is_empty() {
                    parts.push(json!({"text":options.prompt}));
                }
                parts.push(json!({"inlineData":{"mimeType":options.mime_type, "data":STANDARD.encode(image)}}));
                c.command(client_turn("user", &parts, options.silent))
                    .await?;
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
        Box::pin(self.tool_result(s, id, result, false))
    }
    fn submit_tool_error<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(self.tool_result(s, id, result, true))
    }

    fn reconfigure<'a>(
        &'a self,
        session: Arc<VoiceSession>,
        options: &'a ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self
                .sessions
                .get(&session)
                .ok_or("Gemini Live session is not connected")?;
            if let Some(update) = config::update(options)? {
                c.command(Action::Send(update)).await?;
            }
            Ok(())
        })
    }

    fn interrupt<'a>(&'a self, _s: &'a VoiceSession) -> VoiceFuture<'a> {
        // Google cancels generation on server-detected speech. Its automatic
        // VAD protocol has no independent client cancellation message.
        Box::pin(async { Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into()) })
    }

    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(session) {
                c.stop().await;
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.sessions.close().await;
            Ok(())
        })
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
