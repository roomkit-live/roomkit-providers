//! OpenAI Realtime GA sessions with 24 kHz PCM, transcripts and image input.
mod config;
mod connection;
mod events;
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

/// A session-oriented client for the OpenAI Realtime API.
pub struct OpenAIRealtimeProvider {
    config: Arc<OpenAiRealtimeConfig>,
    connections: Sessions<Action, Option<String>>,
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
        _s: Arc<VoiceSession>,
        _o: &'a roomkit_realtime::ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async { Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into()) })
    }
    fn supports_tools(&self) -> bool {
        false
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let settings = Settings::new(o)?;
            let config = Arc::clone(&self.config);
            let secrets = Secrets::of([config.api_key.clone()]);
            let turn = events::Turn::new(secrets.clone());
            self.connections
                .start(
                    s,
                    settings.detail,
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
                if !audio.len().is_multiple_of(2) {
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
            if let Some(detail) = &c.settings {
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
    fn submit_tool_result<'a>(
        &'a self,
        _s: &'a VoiceSession,
        _id: &'a str,
        _value: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async { Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into()) })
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
