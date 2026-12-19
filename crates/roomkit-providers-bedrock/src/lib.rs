//! Amazon Nova Sonic through the bidirectional Amazon Bedrock Runtime API.
mod config;
mod input;
mod stream;
mod turn;

use bytes::Bytes;
pub use config::NovaSonicConfig;
use input::Prompt;
use roomkit::voice::{VoiceFuture, VoiceInfo, VoiceSession};
use roomkit_ai::ModelInfo;
use roomkit_providers_client::realtime::{Callbacks, Sessions};
use roomkit_realtime::{
    ConnectOptions, InjectTextOptions, InjectionStatus, RealtimeVoiceProvider,
    VoiceInjectionResult, placed_intent,
};
use std::sync::{
    Arc, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use turn::{Action, Turn};

type Result<T> = std::result::Result<T, roomkit::ChannelError>;
const MODEL: &str = "amazon.nova-2-5-sonic";

/// A reusable provider. Each voice session has its own Sonic conversation and tool calls.
pub struct NovaSonicProvider {
    config: aws_sdk_bedrockruntime::Config,
    connections: Sessions<Action, Arc<AtomicBool>>,
    callbacks: Arc<Callbacks>,
}

impl std::fmt::Debug for NovaSonicProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NovaSonicProvider")
            .field("region", &self.config.region())
            .finish_non_exhaustive()
    }
}

impl NovaSonicProvider {
    /// Validate settings without opening a billable session.
    ///
    /// # Errors
    /// Returns an error for missing credentials or an invalid region.
    pub fn new(config: NovaSonicConfig) -> Result<Self> {
        Ok(Self {
            config: config.into_sdk()?,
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

impl RealtimeVoiceProvider for NovaSonicProvider {
    fn name(&self) -> &'static str {
        "NovaSonicProvider"
    }
    fn model_name(&self) -> &str {
        MODEL
    }
    fn available_models() -> Vec<ModelInfo> {
        vec![ModelInfo {
            display_name: Some("Amazon Nova 2.5 Sonic".into()),
            supports_vision: Some(false),
            capabilities: vec!["speech_to_speech".into(), "tools".into()],
            ..ModelInfo::new(MODEL)
        }]
    }
    fn available_voices() -> Vec<VoiceInfo> {
        [
            ("en-US", "tiffany"),
            ("en-US", "matthew"),
            ("en-GB", "amy"),
            ("en-AU", "olivia"),
            ("en-IN", "kiara"),
            ("en-IN", "arjun"),
            ("fr-FR", "ambre"),
            ("fr-FR", "florian"),
            ("it-IT", "beatrice"),
            ("it-IT", "lorenzo"),
            ("de-DE", "tina"),
            ("de-DE", "lennart"),
            ("es-US", "lupe"),
            ("es-US", "carlos"),
            ("pt-BR", "carolina"),
            ("pt-BR", "leo"),
        ]
        .into_iter()
        .map(|(locale, id)| VoiceInfo {
            language: Some(locale.into()),
            ..VoiceInfo::new(id)
        })
        .collect()
    }
    fn supports_mid_session_reconfigure(&self) -> bool {
        false
    }
    fn event_role(&self) -> &'static str {
        "user"
    }
    // The model listens continuously, but the wire has explicit boundaries.
    // RoomKit must flush the transport on speech_started.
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
            let (prompt, setup) = Prompt::start(o)?;
            let id = prompt.name.to_string();
            let config = self.config.clone();
            let responding = Arc::new(AtomicBool::new(false));
            let turn = Turn::new(prompt, Arc::clone(&responding));
            self.connections
                .start(
                    s,
                    responding,
                    Arc::clone(&self.callbacks),
                    async move {
                        let wire = stream::open(config, setup).await?;
                        Ok((wire, Some(id)))
                    },
                    turn,
                )
                .await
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
            let Some(c) = self.connections.get(s) else {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("voice_not_connected".into()),
                    retryable: true,
                }));
            };
            if o.silent {
                return Ok(Some(VoiceInjectionResult {
                    status: InjectionStatus::NotSent,
                    reason: Some("silent_injection_unsupported".into()),
                    retryable: false,
                }));
            }
            // Cross-modal text during a live prompt always has the USER role.
            let content = if placed_intent(self, &o.role) == "assistant" {
                format!(
                    "Say this to the user now, then listen: {}",
                    roomkit_core::rules::transcript::quoted(text, 2000)
                )
            } else {
                text.to_owned()
            };
            c.command(Action::Text(content)).await?;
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
                c.command(Action::Output(id.into(), result.into())).await?;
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

#[cfg(test)]
mod tests;
