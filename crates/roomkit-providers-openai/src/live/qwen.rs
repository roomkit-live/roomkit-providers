//! Qwen Audio Live speaks a duplex session protocol with hosted reasoning.
mod config;
mod wire;
use super::{
    Result,
    callbacks::{self, Callbacks},
    lock, unsent,
};
use bytes::Bytes;
pub use config::QwenLiveConfig;
use roomkit::{
    model::Metadata,
    voice::{VoiceFuture, VoiceInfo, VoiceSession},
};
use roomkit_providers_client::realtime::Sessions;
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    VoiceInjectionResult, placed_intent,
};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wire::{Action, Wire};

const VOICES: [(&str, &str); 12] = [
    ("zhixia", "Friendly, candid, natural and humorous"),
    ("yunshu", "Calm, intelligent, rational and clear"),
    ("xiaoman", "Bright, enthusiastic, open and sincere"),
    ("wanfeng", "Gentle, considerate, patient and thorough"),
    ("qingyou", "Fresh, straightforward, logical and clear"),
    ("poxiao", "Positive, decisive, crisp and efficient"),
    ("maiya", "Curious, playful, humorous and witty"),
    ("wulong", "Sophisticated, humorous, relaxed and composed"),
    ("xuesong", "Calm, confident, warm and inclusive"),
    ("tinglan", "Good at listening, empathetic and attentive"),
    ("xiyu", "Insightful yet simple, responds naturally"),
    ("nanchuan", "Relatable to daily life, expressive and clear"),
];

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
    /// Refuses invalid credentials, region, turn gap or URL, and settings the
    /// selected model does not have.
    pub fn new(config: QwenLiveConfig) -> Result<Self> {
        config.check()?;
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
        &self.config.model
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
        [
            (config::LIVE_4, "Qwen Audio 4 Live"),
            (config::LIVE_3_1, "Qwen Audio 3.1 Live"),
        ]
        .map(|(id, name)| roomkit_ai::ModelInfo {
            display_name: Some(name.into()),
            ..roomkit_ai::ModelInfo::new(id)
        })
        .to_vec()
    }
    /// The built-in voices of `qwen-audio-4-live`, whose default is `zhixia`.
    /// `qwen-audio-3.1-live` has all but the last three.
    fn available_voices() -> Vec<VoiceInfo> {
        VOICES
            .map(|(id, style)| VoiceInfo {
                description: Some(style.into()),
                ..VoiceInfo::new(id)
            })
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

impl std::fmt::Debug for QwenLiveProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenLiveProvider").finish_non_exhaustive()
    }
}
