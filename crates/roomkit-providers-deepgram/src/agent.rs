//! Deepgram Voice Agent sessions, independent of the transcription client.
mod settings;
mod wire;
use bytes::Bytes;
use roomkit::{
    ChannelError,
    model::Metadata,
    voice::{VoiceFuture, VoiceInfo, VoiceSession},
};
use roomkit_providers_client::realtime::{Callbacks, Sessions, websocket_url};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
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
use tokio::sync::Mutex;
use wire::{Action, Wire};

type Result<T> = std::result::Result<T, ChannelError>;

/// Configure listening, reasoning and speech independently.
#[derive(Clone, serde::Deserialize)]
pub struct DeepgramAgentConfig {
    /// WebSocket access token.
    #[serde(skip)]
    pub api_key: String,
    /// Full voice agent endpoint.
    pub base_url: String,
    /// Recognition model.
    pub listen_model: String,
    /// Listen API version, for example v2 for Flux.
    pub listen_version: Option<String>,
    /// Recognition language.
    pub listen_language: Option<String>,
    /// Managed reasoning service.
    pub think_provider: String,
    /// Reasoning model identifier.
    pub think_model: String,
    /// Default Aura voice.
    pub speak_model: String,
    /// Optional synthesis language.
    pub speak_language: Option<String>,
    /// Custom synthesis provider object.
    pub speak_provider: Option<Value>,
    /// Custom synthesis endpoint and headers.
    pub speak_endpoint: Option<Value>,
    /// Initial phrase.
    pub greeting: Option<String>,
    /// Idle time in seconds between keepalives. Zero disables them.
    pub keepalive_interval: f64,
    /// Warning threshold for a managed system prompt.
    pub max_prompt_chars: Option<u64>,
}

impl DeepgramAgentConfig {
    /// Create the Nova 3, GPT-4o mini and Aura Thalia configuration.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: "wss://agent.deepgram.com/v1/agent/converse".into(),
            listen_model: "nova-3".into(),
            listen_language: None,
            listen_version: None,
            think_model: "gpt-4o-mini".into(),
            think_provider: "open_ai".into(),
            speak_model: "aura-2-thalia-en".into(),
            speak_provider: None,
            speak_language: None,
            speak_endpoint: None,
            greeting: None,
            keepalive_interval: 8.,
            max_prompt_chars: Some(25000),
        }
    }
}

struct Session {
    responding: Arc<AtomicBool>,
    blocks: Mutex<settings::Blocks>,
}

/// Each connection owns its agent settings and unanswered tool calls.
pub struct DeepgramAgentProvider {
    config: Arc<DeepgramAgentConfig>,
    keepalive: Option<Duration>,
    sessions: Sessions<Action, Session>,
    callbacks: Arc<Callbacks>,
}

impl DeepgramAgentProvider {
    /// Validate connection settings without opening a session.
    ///
    /// # Errors
    /// Returns an error for invalid credentials, URL, model or keepalive settings.
    pub fn new(config: DeepgramAgentConfig) -> Result<Self> {
        websocket_url(&config.base_url, "Deepgram")?;
        if [
            &config.api_key,
            &config.listen_model,
            &config.think_provider,
            &config.think_model,
            &config.speak_model,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || config.max_prompt_chars == Some(0)
            || config
                .speak_provider
                .as_ref()
                .is_some_and(|p| p["type"].as_str().is_none_or(str::is_empty))
        {
            return Err("Invalid Deepgram agent settings".into());
        }
        let duration = Duration::try_from_secs_f64(config.keepalive_interval)?;
        if std::time::Instant::now().checked_add(duration).is_none()
            || (config.keepalive_interval > 0.0 && duration < Duration::from_millis(1))
        {
            return Err("Invalid Deepgram keepalive interval".into());
        }
        Ok(Self {
            config: Arc::new(config),
            keepalive: (!duration.is_zero()).then_some(duration),
            sessions: Sessions::default(),
            callbacks: Arc::default(),
        })
    }
}
impl RealtimeVoiceProvider for DeepgramAgentProvider {
    fn name(&self) -> &'static str {
        "DeepgramAgentProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.think_model
    }
    fn available_voices() -> Vec<VoiceInfo> {
        serde_json::from_str(include_str!("agent/voices.json")).unwrap_or_default()
    }
    fn is_responding(&self, id: &str) -> bool {
        self.sessions
            .by_id(id)
            .is_some_and(|s| s.settings.responding.load(Ordering::Relaxed))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let (setup, blocks) = settings::build(&self.config, o)?;
            let responding = Arc::new(AtomicBool::new(false));
            let wire = Wire::new(
                Arc::clone(&responding),
                self.keepalive,
                roomkit_providers_client::Secrets::of([self.config.api_key.clone()]),
            );
            self.sessions
                .start(
                    s,
                    Session {
                        responding,
                        blocks: Mutex::new(blocks),
                    },
                    Arc::clone(&self.callbacks),
                    wire::open(Arc::clone(&self.config), setup),
                    wire,
                )
                .await
        })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s).filter(|_| !audio.is_empty()) {
                c.command(Action::Audio(audio)).await?;
            }
            Ok(())
        })
    }
    fn send_event<'a>(&'a self, s: &'a VoiceSession, event: Metadata) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
                c.command(Action::Send(event.into())).await?;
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
            let role = placed_intent(self, &o.role);
            if o.silent {
                let mut blocks = c.settings.blocks.lock().await;
                let addition = if role == "system" {
                    text.to_owned()
                } else {
                    roomkit_core::rules::transcript::fence("context", text)
                };
                let mut prompt = blocks
                    .think
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if !prompt.is_empty() {
                    prompt.push_str("\n\n");
                }
                prompt.push_str(&addition);
                let next = blocks.update(&ReconfigureOptions {
                    system_prompt: Some(prompt.clone()),
                    ..Default::default()
                })?;
                c.command(Action::Send(json!({"type":"UpdatePrompt","prompt":prompt})))
                    .await?;
                *blocks = next;
            } else {
                let data = if role == "assistant" {
                    json!({"type":"InjectAgentMessage","message":text})
                } else {
                    json!({"type":"InjectUserMessage","content":text})
                };
                c.command(Action::Send(data)).await?;
            }
            Ok(Some(VoiceInjectionResult::new(InjectionStatus::Sent)))
        })
    }
    fn reconfigure<'a>(
        &'a self,
        s: Arc<VoiceSession>,
        o: &'a ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self
                .sessions
                .get(&s)
                .ok_or("Deepgram agent is not connected")?;
            let mut current = c.settings.blocks.lock().await;
            let next = current.update(o)?;
            if current.think != next.think {
                c.command(Action::Send(
                    json!({"type":"UpdateThink","think":next.think}),
                ))
                .await?;
                current.think = next.think;
            }
            if current.speak != next.speak {
                c.command(Action::Send(
                    json!({"type":"UpdateSpeak","speak":next.speak}),
                ))
                .await?;
                current.speak = next.speak;
            }
            current.max = next.max;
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
            if let Some(c) = self.sessions.get(s) {
                c.command(Action::Result(id.into(), result.into())).await?;
            }
            Ok(())
        })
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.sessions.get(s) {
                c.settings.responding.store(false, Ordering::Relaxed);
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
impl std::fmt::Debug for DeepgramAgentProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramAgentProvider")
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for DeepgramAgentConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramAgentConfig")
            .finish_non_exhaustive()
    }
}
