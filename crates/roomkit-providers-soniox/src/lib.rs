//! Server-side Soniox Omnio interactions with audio, typing, UI events, state and tools.
mod wire;
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceSession},
};
use roomkit_providers_client::realtime::{Callbacks, Sessions, websocket_url};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
    VoiceInjectionResult, placed_intent,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use wire::{Action, Turn};
type Result<T> = std::result::Result<T, ChannelError>;

/// Project key and endpoint for server-side interactions.
#[derive(Clone)]
pub struct SonioxOmnioConfig {
    key: String,
    /// Omnio model ID.
    pub model: String,
    /// WebSocket endpoint without credentials or interaction ID.
    pub base_url: String,
    /// Default speaker if the channel has no voice set.
    pub voice: String,
}
impl SonioxOmnioConfig {
    /// Start with Omnio v1 and Maya.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            key: api_key.into(),
            model: "omnio-v1".into(),
            base_url: "wss://interactions-rt.soniox.com/v1/interactions-websocket".into(),
            voice: "Maya".into(),
        }
    }
}
impl std::fmt::Debug for SonioxOmnioConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SonioxOmnioConfig")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}
/// One interaction per RoomKit session.
pub struct SonioxOmnioProvider {
    config: SonioxOmnioConfig,
    connections: Sessions<Action, Arc<AtomicBool>>,
    callbacks: Arc<Callbacks>,
}
impl std::fmt::Debug for SonioxOmnioProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SonioxOmnioProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}
impl SonioxOmnioProvider {
    /// # Errors
    /// Rejects empty credentials and insecure endpoints.
    pub fn new(config: SonioxOmnioConfig) -> Result<Self> {
        let url = websocket_url(&config.base_url, "Soniox")?;
        if url.query().is_some()
            || url.fragment().is_some()
            || config.key.is_empty()
            || !config.key.bytes().all(|b| b.is_ascii_graphic())
            || config.model.trim().is_empty()
            || config.voice.trim().is_empty()
        {
            return Err("invalid Soniox configuration".into());
        }
        Ok(Self {
            config,
            connections: Sessions::default(),
            callbacks: Arc::default(),
        })
    }
    async fn submit(&self, s: &VoiceSession, msg: Value) -> Result<()> {
        self.connections
            .get(s)
            .ok_or("Omnio is not connected")?
            .command(Action::Json(msg))
            .await
    }
    /// Update or clear application state without prompting a reply.
    /// # Errors
    /// Invalid state entry or inactive session.
    pub async fn set_state(
        &self,
        s: &VoiceSession,
        name: &str,
        content: Option<&str>,
    ) -> Result<()> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || content.is_some_and(|s| s.trim().is_empty() || s.len() > 4000)
        {
            return Err("invalid Omnio state entry".into());
        }
        self.submit(s, json!({"type":"state","name":name,"content":content}))
            .await
    }
    /// Report a user action without granting it system authority.
    /// # Errors
    /// The session must be active.
    pub async fn user_event(&self, s: &VoiceSession, content: &str) -> Result<()> {
        self.submit(s, json!({"type":"event","source":"user","content":content}))
            .await
    }
}
macro_rules! subscribe {
    ($method:ident, $field:ident, $callback:ident) => {
        fn $method(&self, cb: roomkit_realtime::$callback) {
            self.callbacks
                .$field
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(cb);
        }
    };
}

impl RealtimeVoiceProvider for SonioxOmnioProvider {
    fn name(&self) -> &'static str {
        "SonioxOmnioProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    fn full_duplex(&self) -> bool {
        false
    }
    fn is_responding(&self, id: &str) -> bool {
        self.connections
            .by_id(id)
            .is_some_and(|c| c.settings.load(Ordering::Acquire))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let request = wire::create(&self.config, o)?;
            let config = self.config.clone();
            let active = Arc::new(AtomicBool::new(false));
            let turn = Turn::new(Arc::clone(&active), o.output_sample_rate);
            self.connections
                .start(
                    s,
                    active,
                    Arc::clone(&self.callbacks),
                    async move { wire::open(config, request).await },
                    turn,
                )
                .await
        })
    }
    fn reconfigure<'a>(
        &'a self,
        s: Arc<VoiceSession>,
        o: &'a ReconfigureOptions,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            if o.voice.is_some()
                || o.system_prompt.is_some()
                || o.tools.is_some()
                || o.temperature.is_some()
            {
                return Err("Omnio voice, instructions and tools are fixed at connection".into());
            }
            let pc = o
                .provider_config
                .as_ref()
                .filter(|m| m.len() == 1)
                .ok_or("expected an Omnio state or user_event update")?;
            if let Some(text) = pc.get("user_event").and_then(Value::as_str) {
                return self.user_event(&s, text).await;
            }
            let state = pc.get("state").ok_or("unsupported Omnio update")?;
            let name = state["name"].as_str().ok_or("missing state name")?;
            let content = state
                .get("content")
                .filter(|x| x.is_null() || x.is_string())
                .ok_or("expected text or null")?;
            self.set_state(&s, name, content.as_str()).await
        })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, data: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !data.len().is_multiple_of(2) {
                return Err("incomplete PCM16 sample".into());
            }
            if !data.is_empty()
                && let Some(c) = self.connections.get(s)
            {
                c.command(Action::Audio(data)).await?;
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
            if o.silent || self.connections.get(s).is_none() {
                return Ok(Some(VoiceInjectionResult::new(InjectionStatus::NotSent)));
            }
            let msg = match placed_intent(self, &o.role) {
                "user" => json!({"type":"user_text","text":text}),
                "system" => json!({"type":"event","source":"system","content":text}),
                _ => return Ok(Some(VoiceInjectionResult::new(InjectionStatus::NotSent))),
            };
            self.submit(s, msg).await?;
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
            self.submit(
                s,
                json!({"type":"tool_result","call_id":id,"result":result}),
            )
            .await
        })
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move { self.submit(s, json!({"type":"stop_agent_output"})).await })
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
