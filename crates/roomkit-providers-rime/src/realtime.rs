//! Turn-based Prism conversations with acknowledged writes and continuous input.
mod settings;
mod tools;
mod wire;
use super::Result;
use bytes::Bytes;
use roomkit::voice::{VoiceFuture, VoiceInfo, VoiceSession};
use roomkit_providers_client::realtime::{Callbacks, Connection, Sessions};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
    VoiceInjectionResult, placed_intent,
};
use serde_json::{Value, json};
pub use settings::RimeRealtimeConfig;
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    sync::{Mutex, oneshot, watch},
    time::timeout,
};
use wire::{Action, State, Wire};

struct Call {
    state: Arc<State>,
    ready: watch::Receiver<bool>,
    fixed: Value,
    injection: Mutex<()>,
    update: Mutex<()>,
}
type Active = Connection<Action, Call>;

/// One socket per call, with independent tool rounds and playback accounting.
pub struct RimeRealtimeProvider {
    config: Arc<RimeRealtimeConfig>,
    timeout: Duration,
    callbacks: Arc<Callbacks>,
    sessions: Sessions<Action, Call>,
}
impl RimeRealtimeProvider {
    /// # Errors
    /// Rejects invalid settings and insecure remote endpoints before any I/O.
    pub fn new(config: RimeRealtimeConfig) -> Result<Self> {
        let timeout = config.validate()?;
        Ok(Self {
            config: Arc::new(config),
            timeout,
            callbacks: Arc::default(),
            sessions: Sessions::default(),
        })
    }
    fn active(&self, s: &VoiceSession) -> Result<Arc<Active>> {
        self.sessions
            .get(s)
            .ok_or_else(|| "Prism session is not connected".into())
    }
    async fn receipt(
        &self,
        c: &Active,
        data: Value,
        expected: &'static str,
    ) -> Result<Option<String>> {
        let (tx, rx) = oneshot::channel();
        timeout(self.timeout, async {
            c.command(Action::Request(data, expected, tx)).await?;
            rx.await?
        })
        .await?
    }
    async fn request(&self, c: &Active, data: Value, expected: &'static str) -> Result<()> {
        if data.to_string().len() > 1024 * 1024 - 128 {
            return Err("Prism event exceeds 1 MiB".into());
        }
        if let Some(code) = self.receipt(c, data, expected).await? {
            return Err(format!("Prism request refused ({code})").into());
        }
        Ok(())
    }
    async fn inject(
        &self,
        c: &Active,
        text: &str,
        role: &str,
        silent: bool,
    ) -> Result<VoiceInjectionResult> {
        let _guard = c.settings.injection.lock().await;
        let (data, expected) = if silent {
            (
                json!({"type":"conversation.item.create","item":{"type":"message","role":role,"text":text}}),
                "conversation.item.created",
            )
        } else {
            let response = typed(text, role)?;
            let mut ready = c.settings.ready.clone();
            match timeout(self.timeout, ready.wait_for(|v| *v)).await {
                Err(_) => return Ok(refused("busy", true)),
                Ok(Err(_)) => return Ok(refused("disconnected", false)),
                Ok(Ok(_)) => {}
            }
            (
                json!({"type":"response.create","response":response}),
                "response.created",
            )
        };
        Ok(match self.receipt(c, data, expected).await {
            Ok(None) => VoiceInjectionResult::new(InjectionStatus::Sent),
            Ok(Some(code)) => refused(
                &code,
                matches!(
                    code.as_str(),
                    "typed_turn_busy" | "instructions_busy" | "proactive_unavailable"
                ),
            ),
            Err(_) => VoiceInjectionResult {
                status: InjectionStatus::Unknown,
                reason: Some("acknowledgement_lost".into()),
                retryable: false,
            },
        })
    }
}
fn refused(reason: &str, retryable: bool) -> VoiceInjectionResult {
    VoiceInjectionResult {
        status: InjectionStatus::NotSent,
        reason: Some(reason.into()),
        retryable,
    }
}
fn typed(text: &str, role: &str) -> Result<Value> {
    if role == "user" {
        return Ok(json!({"metadata":{"prism_cause":"user_text"},"prism_input_text":text}));
    }
    let instruction = if role == "assistant" {
        let quoted = roomkit_core::rules::transcript::quoted(text, 2000);
        format!("Say this to the user now, as your next words, then listen: {quoted}")
    } else {
        text.to_owned()
    };
    if instruction.chars().count() > 4000 {
        return Err("Prism spoken instruction exceeds 4000 characters".into());
    }
    Ok(json!({"metadata":{"prism_cause":"proactive"},"prism_instruction":instruction}))
}
impl RealtimeVoiceProvider for RimeRealtimeProvider {
    fn name(&self) -> &'static str {
        "RimeRealtime"
    }
    fn model_name(&self) -> &'static str {
        "prism"
    }
    fn available_models() -> Vec<roomkit_ai::ModelInfo> {
        let mut model = roomkit_ai::ModelInfo::new("prism");
        model.display_name = Some("Rime Prism".into());
        model.context_window = Some(65536);
        vec![model]
    }
    fn available_voices() -> Vec<VoiceInfo> {
        settings::VOICES
            .iter()
            .map(|id| {
                let mut v = VoiceInfo::new(*id);
                v.language = Some("en".into());
                v.name = Some(
                    id.chars().take(1).collect::<String>().to_ascii_uppercase()
                        + id.get(1..).unwrap_or_default(),
                );
                v
            })
            .collect()
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        true
    }
    fn is_responding(&self, id: &str) -> bool {
        self.sessions
            .by_id(id)
            .is_some_and(|c| c.settings.state.responding.load(Ordering::Relaxed))
    }
    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !o.server_vad || o.input_sample_rate != 16000 || o.output_sample_rate != 24000 {
                return Err("Prism requires server VAD, 16 kHz input and 24 kHz output".into());
            }
            let config = Arc::clone(&self.config);
            let settings = config.settings(o, None)?;
            let (tx, ready) = watch::channel(false);
            let state = Arc::new(State::default());
            let wire = Wire::new(Arc::clone(&state), tx);
            let call = Call {
                state,
                ready,
                fixed: settings.get("turn_detection").cloned().unwrap_or_default(),
                injection: Mutex::new(()),
                update: Mutex::new(()),
            };
            let limit = self.timeout;
            self.sessions
                .start(
                    s,
                    call,
                    Arc::clone(&self.callbacks),
                    async move { timeout(limit, config.open(settings)).await? },
                    wire,
                )
                .await
        })
    }
    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self.active(s)?;
            if !audio.len().is_multiple_of(2) {
                return Err("Incomplete Prism PCM16 sample".into());
            }
            let mut queue = c
                .settings
                .state
                .audio
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if queue.len() + audio.len() > 5 * 32000 {
                return Err("Prism microphone is over five seconds ahead".into());
            }
            queue.extend(audio);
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
                return Ok(Some(refused("disconnected", false)));
            };
            let role = placed_intent(self, &o.role);
            if !matches!(role, "user" | "assistant" | "system")
                || text.trim().is_empty()
                || text.chars().count() > 4000
            {
                return Err("Invalid Prism injection role or text".into());
            }
            self.inject(&c, text, role, o.silent).await.map(Some)
        })
    }
    fn submit_tool_result<'a>(
        &'a self,
        s: &'a VoiceSession,
        id: &'a str,
        result: &'a str,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self.active(s)?;
            self.request(&c,json!({"type":"conversation.item.create","item":{"type":"function_call_output","call_id":id,"output":result}}),"conversation.item.created").await
        })
    }
    fn interrupt<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move { self.active(s)?.command(Action::Interrupt).await })
    }
    fn truncate_audio<'a>(&'a self, s: &'a VoiceSession, ms: u64) -> VoiceFuture<'a> {
        Box::pin(async move {
            let c = self.active(s)?;
            self.request(
                &c,
                json!({"type":"conversation.item.truncate","audio_end_ms":ms,"content_index":0}),
                "conversation.item.truncated",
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
            let c = self.active(&s)?;
            let _guard = c.settings.update.lock().await;
            let patch = self.config.settings(&o.into(), Some(&c.settings.fixed))?;
            self.request(
                &c,
                json!({"type":"session.update","session":patch}),
                "session.updated",
            )
            .await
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
    roomkit_providers_client::voice_agent_callbacks!(on_usage, usage, RealtimeUsageCallback;);
}

impl std::fmt::Debug for RimeRealtimeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RimeRealtimeProvider")
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for RimeRealtimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RimeRealtimeConfig").finish_non_exhaustive()
    }
}
