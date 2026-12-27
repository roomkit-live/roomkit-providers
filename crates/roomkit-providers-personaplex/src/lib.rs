//! Self-hosted `PersonaPlex` conversations with mono PCM and Ogg Opus.
mod codec;
mod wire;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use roomkit::{
    ChannelError,
    model::Metadata,
    voice::{VoiceFuture, VoiceInfo, VoiceSession},
};
use roomkit_providers_client::realtime::{
    Callbacks, Sessions, Socket, dial_with_header, websocket_url,
};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, VoiceInjectionResult,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use wire::{Action, Wire};

type Result<T> = std::result::Result<T, ChannelError>;

/// Settings for a self-hosted `PersonaPlex` server.
#[derive(Clone, serde::Deserialize)]
pub struct PersonaPlexConfig {
    /// Secure endpoint, or loopback for development.
    pub server_url: String,
    /// Voice embedding filename on the server.
    pub default_voice_prompt: String,
    /// Quiet interval in seconds before ending a reply.
    pub response_end_timeout: f64,
    /// Omit the seed when negative.
    pub seed: i64,
}
impl Default for PersonaPlexConfig {
    fn default() -> Self {
        Self {
            server_url: "wss://localhost:8998/api/chat".into(),
            default_voice_prompt: "NATF2.pt".into(),
            response_end_timeout: 1.0,
            seed: -1,
        }
    }
}
fn quiet(seconds: f64) -> Result<Duration> {
    let d =
        Duration::try_from_secs_f64(seconds).map_err(|_| "Invalid PersonaPlex response timeout")?;
    if d.is_zero() || tokio::time::Instant::now().checked_add(d).is_none() {
        return Err("Invalid PersonaPlex response timeout".into());
    }
    Ok(d)
}
#[derive(Default, serde::Deserialize)]
struct Settings {
    voice_prompt: Option<String>,
    seed: Option<i64>,
    response_end_timeout: Option<f64>,
}

async fn open(url: url::Url) -> Result<(Socket, Option<String>)> {
    let mut socket = timeout(
        Duration::from_secs(30),
        dial_with_header(url.as_str(), None, "PersonaPlex"),
    )
    .await??;
    timeout(Duration::from_secs(60), async {
        loop {
            match socket.next().await.transpose()? {
                Some(Message::Binary(data)) if data.first() == Some(&0) => break,
                Some(Message::Ping(_) | Message::Pong(_)) => {}
                _ => return Err(ChannelError::from("Expected PersonaPlex handshake")),
            }
        }
        socket
            .send(Message::Binary(Bytes::from_static(&[3, 0])))
            .await?;
        Ok(())
    })
    .await??;
    Ok((socket, None))
}

/// Independent speech and caption streams for each active connection.
pub struct PersonaPlexRealtimeProvider {
    config: PersonaPlexConfig,
    sessions: Sessions<Action, Arc<AtomicBool>>,
    callbacks: Arc<Callbacks>,
}
impl PersonaPlexRealtimeProvider {
    /// # Errors
    /// Rejects insecure remote endpoints or invalid defaults.
    pub fn new(config: PersonaPlexConfig) -> Result<Self> {
        websocket_url(&config.server_url, "PersonaPlex")?;
        quiet(config.response_end_timeout)?;
        if config.default_voice_prompt.trim().is_empty() {
            return Err("Missing PersonaPlex voice".into());
        }
        Ok(Self {
            config,
            sessions: Sessions::default(),
            callbacks: Arc::default(),
        })
    }
    fn setup(&self, o: &ConnectOptions, responding: Arc<AtomicBool>) -> Result<(url::Url, Wire)> {
        if o.output_sample_rate != 24000 {
            return Err("PersonaPlex requires 24 kHz output".into());
        }
        let pc: Settings = serde_json::from_value(serde_json::to_value(
            o.provider_config.clone().unwrap_or_default(),
        )?)
        .map_err(|_| "Invalid PersonaPlex session settings")?;
        let mut url = websocket_url(&self.config.server_url, "PersonaPlex")?;
        let voice = o
            .voice
            .as_deref()
            .or(pc.voice_prompt.as_deref())
            .unwrap_or(&self.config.default_voice_prompt);
        url.query_pairs_mut()
            .append_pair("voice_prompt", voice)
            .append_pair(
                "text_prompt",
                o.system_prompt.as_deref().unwrap_or_default(),
            );
        let seed = pc.seed.unwrap_or(self.config.seed);
        if seed >= 0 {
            url.query_pairs_mut().append_pair("seed", &seed.to_string());
        }
        let wire = Wire {
            codec: codec::Codec::new(o.input_sample_rate)?,
            timeout: quiet(
                pc.response_end_timeout
                    .unwrap_or(self.config.response_end_timeout),
            )?,
            responding,
            deadline: None,
            text: String::new(),
        };
        Ok((url, wire))
    }
}
impl RealtimeVoiceProvider for PersonaPlexRealtimeProvider {
    fn name(&self) -> &'static str {
        "PersonaPlexRealtimeProvider"
    }
    fn supports_tools(&self) -> bool {
        false
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn reconfigure<'a>(
        &'a self,
        _: Arc<VoiceSession>,
        _: &'a roomkit_realtime::ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async { Err("PersonaPlex takes its settings at connection time".into()) })
    }
    fn available_voices() -> Vec<VoiceInfo> {
        let mut voices = Vec::new();
        for (prefix, kind, count) in [("NAT", "Natural", 4), ("VAR", "Variety", 5)] {
            for (letter, gender) in [("F", "female"), ("M", "male")] {
                for i in 0..count {
                    let name = format!("{prefix}{letter}{i}");
                    let mut voice = VoiceInfo::new(format!("{name}.pt"));
                    voice.name = Some(name);
                    voice.gender = Some(gender.into());
                    voice.description = Some(kind.into());
                    voices.push(voice);
                }
            }
        }
        voices
    }
    fn is_responding(&self, id: &str) -> bool {
        self.sessions
            .by_id(id)
            .is_some_and(|c| c.settings.load(Ordering::Relaxed))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let responding = Arc::new(AtomicBool::new(false));
            let (url, wire) = self.setup(o, Arc::clone(&responding))?;
            self.sessions
                .start(s, responding, Arc::clone(&self.callbacks), open(url), wire)
                .await
        })
    }
    fn send_event<'a>(&'a self, s: &'a VoiceSession, event: Metadata) -> VoiceFuture<'a> {
        Box::pin(async move {
            let Some(c) = self.sessions.get(s) else {
                return Ok(());
            };
            match event.get("type").and_then(serde_json::Value::as_str) {
                Some("ping") => c.command(Action::Ping).await,
                Some("control") => {
                    let action = event
                        .get("action")
                        .map_or(Some(0), serde_json::Value::as_u64)
                        .filter(|n| *n <= 3)
                        .ok_or("Invalid PersonaPlex control")?;
                    c.command(Action::Control(u8::try_from(action)?)).await
                }
                _ => Ok(()),
            }
        })
    }
    fn inject_text<'a>(
        &'a self,
        _: &'a VoiceSession,
        _: &'a str,
        _: &'a InjectTextOptions,
    ) -> VoiceFuture<'a, Option<VoiceInjectionResult>> {
        Box::pin(async {
            Ok(Some(VoiceInjectionResult {
                status: InjectionStatus::NotSent,
                reason: Some("voice_injection_unsupported".into()),
                retryable: false,
            }))
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        _: &'a VoiceSession,
        _: &'a str,
        _: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async { Ok(()) })
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
                c.command(Action::Control(2)).await?;
            }
            Ok(())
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

impl std::fmt::Debug for PersonaPlexRealtimeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonaPlexRealtimeProvider")
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for PersonaPlexConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonaPlexConfig").finish_non_exhaustive()
    }
}
