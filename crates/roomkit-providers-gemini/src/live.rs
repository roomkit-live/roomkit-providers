//! Gemini Live speech-to-speech sessions on the Gemini Developer API.
mod captions;
mod catalog;
mod config;
mod duplex;
mod input;
mod resumption;
mod turn;
mod usage;
mod wire;

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
pub use config::GeminiLiveConfig;
use input::Input;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceSession},
};
use roomkit_ai::ToolResultPart;
use roomkit_providers_client::realtime::{Callbacks, Sessions};
use roomkit_realtime::{
    ConnectOptions, InjectImageOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    ReconfigureOptions, VoiceInjectionResult, placed_intent,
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
    sessions: Sessions<Action, Settings>,
    callbacks: Arc<Callbacks>,
}

struct Settings {
    manual_activity: bool,
    rate: u32,
    last_video: Mutex<Option<tokio::time::Instant>>,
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

    fn activity<'a>(&'a self, session: &'a VoiceSession, marker: &'static str) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self
                .sessions
                .get(session)
                .filter(|c| c.settings.manual_activity)
            {
                c.command(Action::Send(json!({"realtimeInput":{(marker):{}}})))
                    .await?;
            }
            Ok(())
        })
    }

    async fn tool_result(
        &self,
        session: &VoiceSession,
        id: &str,
        result: &str,
        is_error: bool,
        parts: Vec<Value>,
    ) -> Result<()> {
        if let Some(c) = self.sessions.get(session) {
            c.command(Action::ToolResult {
                id: id.into(),
                text: result.into(),
                is_error,
                parts,
            })
            .await?;
        }
        Ok(())
    }
}

/// A tool's parts as a `FunctionResponse`: its text, an image's `[image]`
/// mark where it cannot go, and each image that can as an inline part. Only
/// a data URI's bytes go: a reference the API might refuse would close the
/// session.
fn function_response_parts(parts: &[ToolResultPart]) -> (String, Vec<Value>) {
    let mut texts = Vec::new();
    let mut images = Vec::new();
    for part in parts {
        match part {
            ToolResultPart::Text(text) => texts.push(text.text.clone()),
            ToolResultPart::Image(image) => {
                let inline = image
                    .url
                    .starts_with("data:")
                    .then(|| roomkit_ai::image_part_base64(image, "gemini").ok())
                    .flatten();
                if let Some((kind, data)) = inline {
                    images.push(json!({"inlineData": {"mimeType": kind, "data": data}}));
                } else {
                    texts.push("[image]".to_owned());
                }
            }
        }
    }
    (texts.join("\n"), images)
}

impl std::fmt::Debug for GeminiLiveProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiLiveProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl RealtimeVoiceProvider for GeminiLiveProvider {
    fn available_models() -> Vec<roomkit_ai::ModelInfo> {
        catalog::models()
    }

    fn available_voices() -> Vec<roomkit::voice::VoiceInfo> {
        catalog::voices()
    }

    fn name(&self) -> &'static str {
        "GeminiLiveProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }

    fn full_duplex(&self) -> bool {
        self.config.is_duplex()
    }

    fn connect<'a>(
        &'a self,
        session: Arc<VoiceSession>,
        options: &'a ConnectOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let settings = Settings {
                manual_activity: !options.server_vad,
                rate: options.input_sample_rate,
                last_video: Mutex::default(),
            };
            if self.full_duplex() {
                return self.connect_duplex(session, options, settings).await;
            }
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
                    (!text.is_empty()).then(|| self.config.text_turn(role, text))
                })
                .collect::<Vec<_>>();
            let config = Arc::clone(&self.config);
            let wire = Wire::new(Arc::clone(&config), setup.clone(), history.clone());
            self.sessions
                .start(
                    session,
                    settings,
                    Arc::clone(&self.callbacks),
                    async move { wire::open(&config, &setup, &history).await },
                    wire,
                )
                .await
        })
    }

    fn send_activity_start<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        self.activity(session, "activityStart")
    }

    fn send_activity_end<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        self.activity(session, "activityEnd")
    }

    fn send_audio<'a>(&'a self, session: &'a VoiceSession, pcm: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(session) {
                if !pcm.len().is_multiple_of(2) {
                    return Err("incomplete PCM16 sample".into());
                }
                let audio = if self.full_duplex() {
                    if pcm.is_empty() {
                        return Ok(());
                    }
                    duplex::audio(&pcm)
                } else {
                    json!({"realtimeInput":{"audio":{
                        "mimeType":format!("audio/pcm;rate={}",c.settings.rate),"data":STANDARD.encode(pcm)
                    }}})
                };
                c.command(Action::Audio(audio)).await?;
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
            if self.full_duplex() {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("gemini_duplex_text_unsupported".into()),
                    retryable: false,
                }));
            }
            // An event uses the system intent (RFC §12.4). Its marker tells
            // Gemini what it is when sent as user text.
            let (role, text) = match placed_intent(self, &options.role) {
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
            c.command(Action::Input(Input::Text {
                role,
                text,
                silent: options.silent,
            }))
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
            let c = self
                .sessions
                .get(session)
                .ok_or("Gemini Live session is not connected")?;
            if self.full_duplex() {
                let frame = duplex::video(&c.settings, &image, options)?;
                return c.command(Action::Send(frame)).await;
            }
            c.command(Action::Input(Input::Image {
                blob: json!({"mimeType":options.mime_type, "data":STANDARD.encode(image)}),
                prompt: options.prompt.clone(),
                silent: options.silent,
            }))
            .await
        })
    }

    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(self.tool_result(s, id, result, false, Vec::new()))
    }
    /// The 3.8 models read a `FunctionResponse`'s image parts (RFC §12.4;
    /// verified against the live API, 2026-12-09).
    fn supports_tool_result_images(&self) -> bool {
        self.config.model_id().starts_with("gemini-3.8-live")
    }
    fn submit_tool_parts<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        parts: &'a [ToolResultPart],
    ) -> VoiceFuture<'a> {
        let (text, images) = function_response_parts(parts);
        Box::pin(async move { self.tool_result(s, id, &text, false, images).await })
    }
    fn submit_tool_error<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(self.tool_result(s, id, result, true, Vec::new()))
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
            let update = if self.full_duplex() {
                duplex::update(options)?
            } else {
                config::update(options)?
            };
            if let Some(update) = update {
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
