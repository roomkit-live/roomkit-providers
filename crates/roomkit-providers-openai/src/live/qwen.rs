//! Qwen Audio Live speaks a duplex session protocol with hosted reasoning.
mod wire;
use super::{
    Result,
    callbacks::{self, Callbacks},
    lock, unsent,
};
use bytes::Bytes;
use roomkit::{
    model::Metadata,
    voice::{VoiceFuture, VoiceInfo, VoiceSession},
};
use roomkit_providers_client::realtime::{Sessions, websocket_url};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    VoiceInjectionResult, placed_intent,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use wire::{Action, Wire};

const FRONTEND: &str = "qwen-audio-4.0-realtime-preview";

/// Regional `QwenCloud` duplex session and its hosted reasoning model.
#[derive(Clone)]
pub struct QwenLiveConfig {
    api_key: String,
    /// One of ap-southeast-1 or cn-beijing.
    pub region: String,
    /// Optional complete WebSocket address, for a gateway or test peer.
    pub base_url: Option<String>,
    /// Hosted model which performs reasoning.
    pub backend_model: String,
    /// Instructions for the hosted model.
    pub backend_instructions: Option<String>,
    /// Allow the voice model to call application tools.
    pub frontend_tools: bool,
    /// Quiet period that completes each speaker's transcript.
    pub turn_gap: Duration,
}
impl QwenLiveConfig {
    /// Use the Singapore endpoint, Qwen4 Max and no application tools.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            region: "ap-southeast-1".into(),
            base_url: None,
            backend_model: "qwen4-max".into(),
            backend_instructions: None,
            frontend_tools: false,
            turn_gap: Duration::from_millis(800),
        }
    }
    fn url(&self) -> Result<reqwest::Url> {
        if !matches!(self.region.as_str(), "ap-southeast-1" | "cn-beijing") {
            return Err("Unsupported Qwen Audio Live region".into());
        }
        if self.api_key.trim().is_empty()
            || self.backend_model.trim().is_empty()
            || self.turn_gap.is_zero()
            || tokio::time::Instant::now()
                .checked_add(self.turn_gap)
                .is_none()
        {
            return Err(
                "Qwen Live requires credentials, a hosted model and a positive turn gap".into(),
            );
        }
        // The routing alias on the endpoint differs from the frontend in session.update.
        let endpoint = format!(
            "wss://{}.maas.qwencloudapi.com/api-ws/v1/live?model=qwen-audio-3.1-live",
            self.region
        );
        websocket_url(self.base_url.as_deref().unwrap_or(&endpoint), "Qwen Live")
    }
    fn setup(&self, options: &ConnectOptions) -> Result<Value> {
        if options.input_sample_rate != 16000
            || options.output_sample_rate != 24000
            || !options.server_vad
        {
            return Err("Qwen Live requires 16 kHz input, 24 kHz output and server VAD".into());
        }
        if options.temperature.is_some()
            || options
                .provider_config
                .as_ref()
                .is_some_and(|c| !c.is_empty())
        {
            return Err("Unsupported Qwen Live session settings".into());
        }
        let mut backend = Metadata::new();
        backend.insert("model".into(), json!(self.backend_model));
        if let Some(prompt) = &self.backend_instructions {
            backend.insert("instructions".into(), json!(prompt));
        }
        let mut session = Metadata::new();
        session.insert("model".into(), json!(FRONTEND));
        session.insert("turn_detection".into(), json!({"type":"duplex"}));
        session.insert("modalities".into(), json!(["text", "audio"]));
        session.insert(
            "delegation".into(),
            json!({"type":"responses","responses":backend}),
        );
        if let Some(tools) = options.tools.as_deref().filter(|t| !t.is_empty()) {
            if !self.frontend_tools {
                return Err("Qwen Live requires frontend_tools for application tools".into());
            }
            session.insert("tools".into(), json!(super::format_tools(tools)));
        }
        if let Some(prompt) = &options.system_prompt {
            session.insert("instructions".into(), json!(prompt));
        }
        if let Some(voice) = &options.voice {
            session.insert("voice".into(), json!(voice));
        }
        Ok(json!({"type":"session.update","session":session,"event_id":"0"}))
    }
}

/// Full-duplex speech with independent input and output transcripts.
pub struct QwenLiveProvider {
    config: Arc<QwenLiveConfig>,
    sessions: Sessions<Action, Arc<AtomicBool>>,
    callbacks: Arc<Callbacks>,
}
impl QwenLiveProvider {
    /// Configure the provider without starting a conversation.
    ///
    /// # Errors
    /// Refuses invalid credentials, region, model, turn gap or URL.
    pub fn new(config: QwenLiveConfig) -> Result<Self> {
        config.url()?;
        Ok(Self {
            config: Arc::new(config),
            sessions: Sessions::default(),
            callbacks: Arc::default(),
        })
    }
}
impl RealtimeVoiceProvider for QwenLiveProvider {
    fn name(&self) -> &'static str {
        "QwenLive"
    }
    fn model_name(&self) -> &str {
        FRONTEND
    }
    fn full_duplex(&self) -> bool {
        true
    }
    fn supports_tools(&self) -> bool {
        self.config.frontend_tools
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn available_models() -> Vec<roomkit_ai::ModelInfo> {
        vec![roomkit_ai::ModelInfo {
            display_name: Some("Qwen Audio 4.0 Realtime Preview".into()),
            ..roomkit_ai::ModelInfo::new(FRONTEND)
        }]
    }
    fn available_voices() -> Vec<VoiceInfo> {
        [
            "yunshu", "xiaoman", "wanfeng", "qingyou", "poxiao", "maiya", "wulong", "xuesong",
        ]
        .map(VoiceInfo::new)
        .to_vec()
    }
    fn is_responding(&self, id: &str) -> bool {
        self.sessions
            .by_id(id)
            .is_some_and(|c| c.settings.load(Ordering::Acquire))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let setup = self.config.setup(o)?;
            let responding = Arc::new(AtomicBool::default());
            let wire = Wire::new(&self.config, &setup, Arc::clone(&responding));
            self.sessions
                .start(
                    Arc::clone(&s),
                    responding,
                    Arc::clone(&self.callbacks),
                    wire::open(
                        Arc::clone(&self.config),
                        setup,
                        s,
                        Arc::clone(&self.callbacks),
                    ),
                    wire,
                )
                .await
        })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !audio.len().is_multiple_of(2) {
                return Err("Incomplete PCM16 sample".into());
            }
            if let Some(c) = self.sessions.get(s).filter(|_| !audio.is_empty()) {
                c.command(Action::Audio(audio)).await?;
            }
            Ok(())
        })
    }
    fn send_event<'a>(&'a self, s: &'a VoiceSession, event: Metadata) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self
                .sessions
                .get(s)
                .ok_or("Qwen Live session is not connected")?;
            c.command(Action::Send(event.into())).await
        })
    }
    fn inject_text<'a>(
        &'a self,
        s: &'a VoiceSession,
        text: &'a str,
        o: &'a InjectTextOptions,
    ) -> VoiceFuture<'a, Option<VoiceInjectionResult>> {
        Box::pin(async move {
            if placed_intent(self, &o.role) != "user" || o.silent {
                return Ok(Some(unsent("qwen_live_injection_unsupported", false)));
            }
            let Some(c) = self.sessions.get(s) else {
                return Ok(Some(unsent("qwen_session_unavailable", false)));
            };
            c.command(Action::Send(json!({"type":"session.item.create","item":{
                "type":"message","role":"user","content":[{"type":"input_text","text":text}]
            }})))
            .await?;
            Ok(Some(VoiceInjectionResult::new(InjectionStatus::Sent)))
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
                c.command(Action::Result(id.into(), result.into())).await?;
            }
            Ok(())
        })
    }
    fn interrupt<'a>(&'a self, _: &'a VoiceSession) -> VoiceFuture<'a> {
        // The duplex model owns interruptions, including overlapping speech.
        Box::pin(async { Ok(()) })
    }
    fn disconnect<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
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
    callbacks::register_callbacks!();
}

impl std::fmt::Debug for QwenLiveConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenLiveConfig").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for QwenLiveProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenLiveProvider").finish_non_exhaustive()
    }
}
