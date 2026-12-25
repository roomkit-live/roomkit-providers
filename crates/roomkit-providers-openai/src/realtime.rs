//! OpenAI Realtime GA sessions with 24 kHz PCM, transcripts and image input.
mod catalog;
mod config;
mod connection;
mod events;
mod output;
use crate::live::callbacks::Callbacks;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
pub use config::OpenAiRealtimeConfig;
use config::Settings;
use connection::Action;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceSession},
};
use roomkit_providers_client::{Secrets, realtime::Sessions};
use roomkit_realtime::{
    ConnectOptions, InjectImageOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    VoiceInjectionResult, placed_intent,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type Result<T> = std::result::Result<T, ChannelError>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct SessionSettings {
    detail: Mutex<Option<String>>,
    pcm: bool,
}

/// A session-oriented client for the OpenAI Realtime API.
pub struct OpenAIRealtimeProvider {
    config: Arc<OpenAiRealtimeConfig>,
    connections: Sessions<Action, SessionSettings>,
    callbacks: Arc<Callbacks>,
}
impl OpenAIRealtimeProvider {
    /// Configure a provider without opening an upstream session.
    ///
    /// # Errors
    /// Returns an error for a missing model or API key, or an invalid WebSocket endpoint.
    pub fn new(config: OpenAiRealtimeConfig) -> Result<Self> {
        config.url()?;
        Ok(Self {
            config: Arc::new(config),
            connections: Sessions::default(),
            callbacks: Arc::default(),
        })
    }
}
fn message(role: &str, content: &Value) -> Value {
    json!({"type":"conversation.item.create","item":{"type":"message","role":role,"content":content}})
}
impl RealtimeVoiceProvider for OpenAIRealtimeProvider {
    fn available_models() -> Vec<roomkit_ai::ModelInfo> {
        catalog::models()
    }

    fn available_voices() -> Vec<roomkit::voice::VoiceInfo> {
        catalog::voices()
    }

    fn name(&self) -> &'static str {
        "OpenAIRealtimeProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    fn full_duplex(&self) -> bool {
        false
    }
    fn reconfigure<'a>(
        &'a self,
        s: Arc<VoiceSession>,
        o: &'a roomkit_realtime::ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self
                .connections
                .get(&s)
                .ok_or("realtime session is not connected")?;
            let mut patch = serde_json::Map::new();
            if let Some(prompt) = &o.system_prompt {
                patch.insert("instructions".into(), json!(prompt));
            }
            if let Some(voice) = &o.voice {
                patch.insert("audio".into(), json!({"output":{"voice":voice}}));
            }
            if let Some(tools) = &o.tools {
                patch.insert("tools".into(), self.config.tools(tools)?);
            }
            let pc = o.provider_config.as_ref();
            let detail = pc
                .and_then(|p| p.get("image_detail"))
                .map(|v| config::detail(Some(v)))
                .transpose()?;
            if let Some(pc) = pc {
                config::reasoning(pc, &mut patch)?;
            }
            if !patch.is_empty() {
                patch.insert("type".into(), json!("realtime"));
                c.command(Action::Send(
                    json!({"type":"session.update","session":patch}),
                    false,
                ))
                .await?;
            }
            if let Some(detail) = detail {
                *lock(&c.settings.detail) = detail;
            }
            Ok(())
        })
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        true
    }
    fn supports_tools(&self) -> bool {
        true
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let settings = Settings::new(&self.config, o)?;
            let config = Arc::clone(&self.config);
            let secrets = Secrets::of([config.api_key.clone()]);
            let turn = events::Turn::new(secrets.clone());
            self.connections
                .start(
                    s,
                    SessionSettings {
                        detail: Mutex::new(settings.detail),
                        pcm: o.input_sample_rate == 24_000,
                    },
                    Arc::clone(&self.callbacks),
                    async move { connection::open(&config, &settings.update, &secrets).await },
                    turn,
                )
                .await
        })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connections.get(s) {
                if c.settings.pcm && !audio.len().is_multiple_of(2) {
                    return Err("incomplete PCM16 sample".into());
                }
                c.command(Action::Send(
                    json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(audio)}),
                    false,
                ))
                .await?;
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
            let Some(c) = self.connections.get(s) else {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("voice_not_connected".into()),
                    retryable: true,
                }));
            };
            // An event's place (RFC §12.4): a system message, its marking
            // saying what it is.
            let (role, text) = match placed_intent(self, &o.role) {
                "assistant" => (
                    "system",
                    format!(
                        "Say this to the user now, as your next words, then listen: {}",
                        roomkit_core::rules::transcript::quoted(text, 2000)
                    ),
                ),
                "system" => ("system", text.to_owned()),
                _ => ("user", text.to_owned()),
            };
            c.command(Action::Send(
                message(role, &json!([{"type":"input_text","text":text}])),
                !o.silent,
            ))
            .await?;
            Ok(Some(VoiceInjectionResult::new(InjectionStatus::Sent)))
        })
    }
    fn inject_image<'a>(
        &'a self,
        s: &'a VoiceSession,
        image: Bytes,
        o: &'a InjectImageOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !matches!(o.mime_type.as_str(), "image/png" | "image/jpeg") {
                return Err("OpenAI Realtime accepts PNG and JPEG images only".into());
            }
            if image.is_empty() {
                return Err("OpenAI Realtime image data must not be empty".into());
            }
            let Some(c) = self.connections.get(s) else {
                return Ok(());
            };
            let mut content = vec![];
            if !o.prompt.is_empty() {
                content.push(json!({"type":"input_text","text":o.prompt}));
            }
            let mut part = json!({"type":"input_image","image_url":format!("data:{};base64,{}",o.mime_type,STANDARD.encode(image))});
            if let Some(detail) = &*lock(&c.settings.detail) {
                part.as_object_mut()
                    .ok_or("invalid input_image object")?
                    .insert("detail".into(), json!(detail));
            }
            content.push(part);
            c.command(Action::Send(
                message("user", &Value::Array(content)),
                !o.silent,
            ))
            .await
        })
    }
    fn supports_tool_result_images(&self) -> bool {
        Self::available_models()
            .iter()
            .any(|model| model.id == self.config.model && model.supports_vision == Some(true))
    }
    fn submit_tool_parts<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        parts: &'a [roomkit_ai::ToolResultPart],
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connections.get(s) {
                let action = output::parts(id, parts, lock(&c.settings.detail).as_deref());
                c.command(action).await?;
            }
            Ok(())
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        value: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connections.get(s) {
                c.command(Action::Result(id.into(), value.into(), None))
                    .await?;
            }
            Ok(())
        })
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connections.get(s) {
                c.command(Action::Cancel).await?;
            }
            Ok(())
        })
    }
    fn disconnect<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connections.get(s) {
                c.stop().await;
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.connections.close().await;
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
    fn on_tool_call(&self, cb: roomkit_realtime::RealtimeToolCallCallback) {
        lock(&self.callbacks.tool_call).push(cb);
    }
    fn on_usage(&self, cb: roomkit_realtime::RealtimeUsageCallback) {
        lock(&self.callbacks.usage).push(cb);
    }
    fn on_tool_call_cancelled(&self, cb: roomkit_realtime::RealtimeToolCallCancelledCallback) {
        lock(&self.callbacks.tool_call_cancelled).push(cb);
    }
    fn on_error(&self, cb: roomkit_realtime::RealtimeErrorCallback) {
        lock(&self.callbacks.error).push(cb);
    }
}

impl std::fmt::Debug for OpenAIRealtimeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAIRealtimeProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}
