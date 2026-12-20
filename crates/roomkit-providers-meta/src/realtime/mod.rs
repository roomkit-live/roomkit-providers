//! Muse Realtime Voice. Each session has a separate WebSocket and tool queue.
mod config;
mod delegation;
mod wire;

use bytes::Bytes;
pub use config::{MetaDelegation, MetaHistoryRole, MetaHistoryTurn, MetaRealtimeConfig};
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceInfo, VoiceSession},
};
use roomkit_ai::ModelInfo;
use roomkit_providers_client::{
    Secrets,
    realtime::{Callbacks, Sessions},
};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
    VoiceInjectionResult, placed_intent,
};
use std::sync::{
    Arc, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use wire::{Action, Turn};
type Result<T> = std::result::Result<T, ChannelError>;

/// Speech-to-speech provider for Meta Model API. The channel supplies 24 kHz PCM16.
pub struct MetaRealtimeProvider {
    config: MetaRealtimeConfig,
    sessions: Sessions<Action, Arc<AtomicBool>>,
    callbacks: Arc<Callbacks>,
}

impl std::fmt::Debug for MetaRealtimeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaRealtimeProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl MetaRealtimeProvider {
    /// Validate the provider without opening a billable session.
    ///
    /// # Errors
    /// Rejects invalid credentials, timing, incompatible modes and unsafe endpoints.
    pub fn new(config: MetaRealtimeConfig) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            sessions: Sessions::default(),
            callbacks: Arc::default(),
        })
    }

    async fn command(&self, s: &VoiceSession, action: Action) -> Result<()> {
        if let Some(c) = self.sessions.get(s) {
            c.command(action).await?;
        }
        Ok(())
    }
}

macro_rules! subscribe {
    ($method:ident,$field:ident,$callback:ident) => {
        fn $method(&self, cb: roomkit_realtime::$callback) {
            self.callbacks
                .$field
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(cb);
        }
    };
}

impl RealtimeVoiceProvider for MetaRealtimeProvider {
    fn name(&self) -> &'static str {
        "MetaRealtimeProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    fn available_models() -> Vec<ModelInfo> {
        vec![ModelInfo {
            display_name: Some("Muse Realtime Voice 1.0".into()),
            supports_vision: Some(false),
            capabilities: vec!["speech_to_speech".into(), "reasoning_delegation".into()],
            ..ModelInfo::new(config::MODEL)
        }]
    }
    fn available_voices() -> Vec<VoiceInfo> {
        // Identifiers grouped by locale and gender from dev.meta.ai/docs/muse-realtime-voice.
        let mut voices = Vec::new();
        for line in include_str!("voices.txt").lines() {
            let mut fields = line.split_whitespace();
            let language = fields.next();
            let gender = fields.next();
            voices.extend(fields.map(|id| VoiceInfo {
                language: language.map(str::to_owned),
                gender: gender.map(str::to_owned),
                ..VoiceInfo::new(id)
            }));
        }
        voices
    }
    // Explicit speech and response boundaries. Let RoomKit flush playback on barge-in.
    fn full_duplex(&self) -> bool {
        false
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn supports_tools(&self) -> bool {
        self.config.delegation == MetaDelegation::Responses
    }
    fn supports_integrator_delegation(&self) -> bool {
        self.config.delegation == MetaDelegation::Client
    }
    fn is_responding(&self, id: &str) -> bool {
        self.sessions
            .by_id(id)
            .is_some_and(|c| c.settings.load(Ordering::Acquire))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let handshake = self.config.handshake(o)?;
            let secrets = Secrets::of([self.config.api_key.clone()]);
            let active = Arc::new(AtomicBool::new(false));
            let turn = Turn::new(
                Arc::clone(&active),
                self.config.delegation,
                o.server_vad,
                secrets.clone(),
            );
            self.sessions
                .start(
                    s,
                    active,
                    Arc::clone(&self.callbacks),
                    wire::open(self.config.base_url.clone(), handshake, secrets),
                    turn,
                )
                .await
        })
    }
    fn reconfigure<'a>(
        &'a self,
        _s: Arc<VoiceSession>,
        _o: &'a ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async { Err("Muse settings are fixed for the session".into()) })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if audio.is_empty() {
                return Ok(());
            }
            if !audio.len().is_multiple_of(2) {
                return Err("incomplete PCM16 sample".into());
            }
            self.command(s, Action::Audio(audio)).await
        })
    }
    fn send_activity_end<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(self.command(s, Action::Commit))
    }
    fn inject_text<'a>(
        &'a self,
        s: &'a VoiceSession,
        text: &'a str,
        o: &'a InjectTextOptions,
    ) -> VoiceFuture<'a, Option<VoiceInjectionResult>> {
        Box::pin(async move {
            let Some(c) = self.sessions.get(s) else {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("voice_not_connected".into()),
                    retryable: true,
                }));
            };
            if text.trim().is_empty() {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("voice_empty_input".into()),
                    retryable: false,
                }));
            }
            let action = Action::instruction(placed_intent(self, &o.role), text, !o.silent);
            c.command(action).await?;
            Ok(Some(VoiceInjectionResult::new(InjectionStatus::Sent)))
        })
    }
    fn submit_delegation_output<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        text: &'a str,
        spoken: bool,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !self.supports_integrator_delegation() {
                return Err("Muse client delegation is disabled".into());
            }
            self.command(s, Action::Delegation(id.into(), text.into(), spoken))
                .await
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !self.supports_tools() {
                return Err("Muse hosted delegation is disabled".into());
            }
            self.command(s, Action::Tool(id.into(), result.into()))
                .await
        })
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(self.command(s, Action::Cancel))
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
    subscribe!(on_delegation, delegation, RealtimeDelegationCallback);
    subscribe!(on_audio, audio, RealtimeAudioCallback);
    subscribe!(
        on_transcription,
        transcription,
        RealtimeTranscriptionCallback
    );
    subscribe!(on_speech_start, speech_start, RealtimeSpeechStartCallback);
    subscribe!(on_speech_end, speech_end, RealtimeSpeechEndCallback);
    subscribe!(
        on_response_start,
        response_start,
        RealtimeResponseStartCallback
    );
    subscribe!(on_response_end, response_end, RealtimeResponseEndCallback);
    subscribe!(on_tool_call, tool_call, RealtimeToolCallCallback);
    subscribe!(
        on_tool_call_cancelled,
        tool_call_cancelled,
        RealtimeToolCallCancelledCallback
    );
    subscribe!(on_usage, usage, RealtimeUsageCallback);
    subscribe!(on_error, error, RealtimeErrorCallback);
}
