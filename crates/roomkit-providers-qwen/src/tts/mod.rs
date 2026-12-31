//! Speech from whole or incremental text over the task protocol.
pub(crate) mod catalog;
mod config;
mod speech;

use crate::{
    Result,
    service::Service,
    task::{Job, Task},
};
pub use config::QwenAudioTTSConfig;
use futures_util::{StreamExt, stream};
use roomkit::{
    model::AudioContent,
    voice::{TtsContext, TtsProvider, VoiceFuture, VoiceInfo, filter_voices},
};
use roomkit_providers_client::realtime::Socket;
use roomkit_providers_speech::{Audio, collect_wav_bounded, duplex::Text, finish_audio};
use serde_json::json;
use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::time::{Instant, timeout};

const NAME: &str = "QwenAudioTTS";
const PCM_LIMIT: usize = 128 * 1024 * 1024;
/// The service closes a socket about 60 seconds after its last task.
const KEPT: Duration = Duration::from_secs(45);
/// How long a kept socket has to answer before a new one replaces it.
const KEPT_ANSWER: Duration = Duration::from_secs(2);

/// A synthesizer that starts to speak before the text is complete.
pub struct QwenAudioTTSProvider {
    config: QwenAudioTTSConfig,
    service: Service,
    kept: Mutex<Option<(Socket, Instant)>>,
}

impl std::fmt::Debug for QwenAudioTTSProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenAudioTTSProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl QwenAudioTTSProvider {
    /// # Errors
    /// Refuses invalid credentials, addresses and voice settings.
    pub fn new(config: QwenAudioTTSConfig) -> Result<Self> {
        config.check()?;
        let service = Service::new(
            NAME,
            &config.api_key,
            &config.region,
            config.base_url.as_deref(),
            config.connect_timeout_s,
            config.timeout_s,
        )?;
        Ok(Self {
            config,
            service,
            kept: Mutex::new(None),
        })
    }

    /// The voices the service offers to every account, without a connection.
    #[must_use]
    pub fn available_voices() -> Vec<VoiceInfo> {
        catalog::presets()
    }

    fn kept(&self) -> Option<Socket> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let (socket, since) = kept.take()?;
        (since.elapsed() < KEPT).then_some(socket)
    }

    /// Keep the socket of a finished task, to spare the next one a handshake.
    fn keep(&self, socket: Socket) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        *kept = Some((socket, Instant::now()));
    }

    async fn start(&self, voice: &str) -> Result<(Task, Socket)> {
        let job = Job {
            task: "tts",
            function: "SpeechSynthesizer",
            model: self.config.model.clone(),
            parameters: self.config.parameters(voice),
            input: json!({}),
        };
        if let Some(mut socket) = self.kept() {
            let task = Task::new(NAME);
            // Whatever is wrong with a kept socket, a new one tells it better.
            if let Ok(Ok(())) = timeout(KEPT_ANSWER, task.run(&mut socket, &job)).await {
                return Ok((task, socket));
            }
        }
        let task = Task::new(NAME);
        let socket = task.start(&self.service, &job).await?;
        Ok((task, socket))
    }

    fn render<'a>(&'a self, text: Text<'a>, voice: Option<&'a str>) -> Audio<'a> {
        let voice = voice
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.config.voice);
        finish_audio(speech::speak(self, text, voice), self.config.sample_rate)
    }
}

impl TtsProvider for QwenAudioTTSProvider {
    fn name(&self) -> &'static str {
        NAME
    }
    fn default_voice(&self) -> Option<&str> {
        Some(&self.config.voice)
    }
    fn supports_streaming_input(&self) -> bool {
        true
    }

    /// The service's voices, then the account's own for this model.
    fn list_voices<'a>(
        &'a self,
        language: Option<&'a str>,
        gender: Option<&'a str>,
        query: Option<&'a str>,
    ) -> VoiceFuture<'a, Vec<VoiceInfo>> {
        Box::pin(async move {
            let mut voices = catalog::presets();
            voices.extend(catalog::custom(&self.service, &self.config.model).await?);
            Ok(filter_voices(voices, language, gender, query))
        })
    }

    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
    ) -> VoiceFuture<'a, AudioContent> {
        Box::pin(collect_wav_bounded(
            self.synthesize_stream(text, voice, None),
            text,
            PCM_LIMIT,
        ))
    }

    fn synthesize_stream<'a>(
        &'a self,
        text: &'a str,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(stream::iter([Ok(text.to_owned())]).boxed(), voice)
    }

    fn synthesize_stream_input<'a>(
        &'a self,
        text: Text<'a>,
        voice: Option<&'a str>,
        _: Option<&'a TtsContext>,
    ) -> Audio<'a> {
        self.render(text, voice)
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            drop(self.kept());
            Ok(())
        })
    }
}
