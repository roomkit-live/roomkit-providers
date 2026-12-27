//! Conversational AI over WebSocket, independent of the REST speech synthesizer.
mod connect;
mod wire;

use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceInfo, VoiceSession},
};
use roomkit_providers_client::realtime::{Callbacks, Sessions, websocket_url};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    VoiceInjectionResult, placed_intent,
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use wire::{Action, Wire};
type Result<T> = std::result::Result<T, ChannelError>;

/// Authentication and turn settings for an existing ElevenLabs agent.
#[derive(Clone, serde::Deserialize)]
pub struct ElevenLabsRealtimeConfig {
    /// API key. Only the configured service receives this credential.
    #[serde(skip)]
    pub api_key: String,
    /// Agent configured on the ElevenLabs dashboard.
    pub agent_id: String,
    /// Obtain a signed URL over HTTPS before opening the socket.
    pub requires_auth: bool,
    /// Regional WebSocket origin.
    pub base_url: String,
    /// Optional additional time limit on a pending client tool.
    pub tool_timeout_s: Option<f64>,
    /// Silence after the last audio frame that ends a turn.
    pub response_idle_ms: u64,
}

impl ElevenLabsRealtimeConfig {
    /// Default to header authentication and 800 ms of quiet to close a turn.
    pub fn new(api_key: impl Into<String>, agent_id: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            agent_id: agent_id.into(),
            requires_auth: false,
            base_url: "wss://api.elevenlabs.io".into(),
            tool_timeout_s: None,
            response_idle_ms: 800,
        }
    }
}

/// Duplex transport for a hosted agent using 16 kHz PCM in both directions.
pub struct ElevenLabsRealtimeProvider {
    config: Arc<ElevenLabsRealtimeConfig>,
    tool_timeout: Option<Duration>,
    sessions: Sessions<Action, Arc<AtomicBool>>,
    callbacks: Arc<Callbacks>,
}

impl ElevenLabsRealtimeProvider {
    /// Validate credentials, endpoint and deadlines without opening a connection.
    ///
    /// # Errors
    /// Missing credentials, an insecure remote URL or an invalid timeout.
    pub fn new(config: ElevenLabsRealtimeConfig) -> Result<Self> {
        websocket_url(&config.base_url, "ElevenLabs")?;
        let tool_timeout = config
            .tool_timeout_s
            .map(Duration::try_from_secs_f64)
            .transpose()?;
        if config.agent_id.trim().is_empty()
            || config.api_key.trim().is_empty()
            || config.response_idle_ms == 0
            || std::time::Instant::now()
                .checked_add(Duration::from_millis(config.response_idle_ms))
                .is_none()
            || tool_timeout
                .is_some_and(|d| d.is_zero() || std::time::Instant::now().checked_add(d).is_none())
        {
            return Err("Invalid ElevenLabs agent configuration".into());
        }
        Ok(Self {
            config: Arc::new(config),
            tool_timeout,
            sessions: Sessions::default(),
            callbacks: Arc::default(),
        })
    }
    fn result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
        error: bool,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
                c.command(Action::Result(id.into(), result.into(), error))
                    .await?;
            }
            Ok(())
        })
    }
}
impl RealtimeVoiceProvider for ElevenLabsRealtimeProvider {
    fn name(&self) -> &'static str {
        "ElevenLabsRealtimeProvider"
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn reconfigure<'a>(
        &'a self,
        _: Arc<VoiceSession>,
        _: &'a roomkit_realtime::ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async { Err("ElevenLabs Agents cannot be reconfigured during a call".into()) })
    }
    fn available_voices() -> Vec<VoiceInfo> {
        super::catalog::voices()
    }
    fn list_voices(&self) -> VoiceFuture<'_, Vec<VoiceInfo>> {
        Box::pin(connect::voices(&self.config))
    }
    fn is_responding(&self, id: &str) -> bool {
        self.sessions
            .by_id(id)
            .is_some_and(|c| c.settings.load(Ordering::Relaxed))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            if o.input_sample_rate != 16000 || o.output_sample_rate != 16000 {
                return Err("ElevenLabs Agents requires 16000 Hz input and output".into());
            }
            let setup = connect::settings(o)?;
            let responding = Arc::new(AtomicBool::new(false));
            let wire = Wire::new(
                Arc::clone(&responding),
                Duration::from_millis(self.config.response_idle_ms),
                self.tool_timeout,
            );
            self.sessions
                .start(
                    s,
                    responding,
                    Arc::clone(&self.callbacks),
                    connect::open(Arc::clone(&self.config), setup),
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
            let data = if o.silent {
                json!({"type":"contextual_update","text":text})
            } else if placed_intent(self, &o.role) == "assistant" {
                let quoted = roomkit_core::rules::transcript::quoted(text, 2000);
                json!({"type":"user_message","text":format!("Say this to the user now, as your next words, then listen: {quoted}")})
            } else {
                json!({"type":"user_message","text":text})
            };
            c.command(Action::Send(data)).await?;
            Ok(Some(VoiceInjectionResult::new(InjectionStatus::Sent)))
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        self.result(s, id, result, false)
    }
    fn submit_tool_error<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        self.result(s, id, result, true)
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
                c.command(Action::Send(json!({"type":"user_activity"})))
                    .await?;
            }
            Ok(())
        })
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
    roomkit_providers_client::voice_agent_callbacks!();
}

impl std::fmt::Debug for ElevenLabsRealtimeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElevenLabsRealtimeProvider")
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for ElevenLabsRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElevenLabsRealtimeConfig")
            .finish_non_exhaustive()
    }
}
