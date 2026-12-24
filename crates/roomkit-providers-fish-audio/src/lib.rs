//! Fish Audio Realtime speech-to-speech sessions over a single WebSocket.
mod tts;
pub use tts::{FishAudioTTSConfig, FishAudioTTSProvider};
pub mod atd;
mod config;
mod wire;

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
pub use config::FishAudioRealtimeConfig;
use roomkit::{
    ChannelError,
    voice::{VoiceFuture, VoiceSession},
};
use roomkit_providers_client::{
    Secrets,
    realtime::{Callbacks, Sessions},
};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider, ReconfigureOptions,
    VoiceInjectionResult, placed_intent,
};
use serde_json::json;
use std::{
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, oneshot};
use wire::{Action, Turn};

type Result<T> = std::result::Result<T, ChannelError>;

struct State {
    server_vad: bool,
    responding: AtomicBool,
    updates: Mutex<()>,
}

/// A reusable provider. Each voice session has its own Fish conversation and tool calls.
pub struct FishAudioRealtimeProvider {
    config: FishAudioRealtimeConfig,
    connections: Sessions<Action, Arc<State>>,
    callbacks: Arc<Callbacks>,
}

impl std::fmt::Debug for FishAudioRealtimeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FishAudioRealtimeProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl FishAudioRealtimeProvider {
    /// Validate settings without opening a billable session.
    ///
    /// # Errors
    /// Returns an error for missing credentials, an invalid endpoint, model or language.
    pub fn new(config: FishAudioRealtimeConfig) -> Result<Self> {
        config.url()?;
        Ok(Self {
            config,
            connections: Sessions::default(),
            callbacks: Arc::default(),
        })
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

impl RealtimeVoiceProvider for FishAudioRealtimeProvider {
    fn name(&self) -> &'static str {
        "FishAudioRealtimeProvider"
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    // The model listens continuously, but the wire has explicit boundaries.
    // RoomKit must flush the transport on speech_started.
    fn full_duplex(&self) -> bool {
        false
    }
    fn is_responding(&self, id: &str) -> bool {
        self.connections
            .by_id(id)
            .is_some_and(|c| c.settings.responding.load(Ordering::Acquire))
    }

    fn connect<'a>(&'a self, s: Arc<VoiceSession>, o: &'a ConnectOptions) -> VoiceFuture<'a> {
        Box::pin(async move {
            let url = self.config.url()?;
            let update = config::initial(&self.config, o)?;
            let key = self.config.api_key.clone();
            let secrets = Secrets::of([key.clone()]);
            let state = Arc::new(State {
                server_vad: o.server_vad,
                responding: AtomicBool::new(false),
                updates: Mutex::new(()),
            });
            let turn = Turn::new(Arc::clone(&state), secrets.clone());
            self.connections
                .start(
                    s,
                    state,
                    Arc::clone(&self.callbacks),
                    async move { wire::open(url, &key, update, secrets).await },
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
            let c = self
                .connections
                .get(&s)
                .ok_or("Fish Audio is not connected")?;
            if self.config.local
                && (o.voice.is_some() || o.provider_config.as_ref().is_some_and(|v| !v.is_empty()))
            {
                return Err("Fish local voice settings are fixed by the server".into());
            }
            let mut patch = config::patch(o, c.settings.server_vad)?;
            patch
                .as_object_mut()
                .ok_or("invalid session update")?
                .insert("event_id".into(), json!("rk_update"));
            let _guard = c.settings.updates.lock().await;
            let (tx, rx) = oneshot::channel();
            c.command(Action::Update(patch, tx)).await?;
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(15), rx).await {
                result?
            } else {
                // An unacknowledged tool or instruction change leaves the policy unknown.
                c.stop().await;
                let message = "Fish Audio session update timed out";
                self.callbacks.error(&s, "session_update_timeout", message);
                Err(message.into())
            }
        })
    }

    fn send_audio<'a>(&'a self, s: &'a VoiceSession, audio: Bytes) -> VoiceFuture<'a> {
        Box::pin(async move {
            if !audio.len().is_multiple_of(2) {
                return Err("incomplete PCM16 sample".into());
            }
            if !audio.is_empty()
                && let Some(c) = self.connections.get(s)
            {
                c.command(Action::Append(
                    json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(audio)}),
                ))
                .await?;
            }
            Ok(())
        })
    }

    fn send_activity_end<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            if let Some(c) = self.connections.get(s)
                && !c.settings.server_vad
            {
                c.command(Action::Commit).await?;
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
            let (role, content) = match placed_intent(self, &o.role) {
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
            let msg = json!({"type":"conversation.item.create","item":{"type":"message","role":role,
                "content":[{"type":"input_text","text":content}]}});
            config::check_size(&msg)?;
            c.command(Action::Text(msg, !o.silent)).await?;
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
            if let Some(c) = self.connections.get(s) {
                let output = json!({"type":"conversation.item.create","item":{"type":"function_call_output",
                    "call_id":id,"output":result}});
                config::check_size(&output)?;
                c.command(Action::Output(id.into(), output)).await?;
            }
            Ok(())
        })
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
