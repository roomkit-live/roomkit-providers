//! Recognition of live audio over the task protocol, and of recordings over HTTPS.
mod config;
mod packets;
mod recording;
mod transcript;

use crate::{
    Result,
    service::Service,
    task::{Event, Job, Task},
};
pub use config::QwenAudioSTTConfig;
use roomkit::voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture};
use roomkit_providers_client::realtime::Socket;
use roomkit_providers_speech::{
    Audio, linear_mono_pcm16,
    remote::{Results, Wire, recognize},
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const NAME: &str = "QwenAudioSTT";
/// The most converted audio one chunk or recording can hold.
const PCM_LIMIT: usize = 16 * 1024 * 1024;

/// Audio this recognizer cannot send, refused before any request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QwenAudioInputError(pub(crate) &'static str);
impl std::fmt::Display for QwenAudioInputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for QwenAudioInputError {}

/// A recognizer which follows a microphone turn after turn and transcribes recordings.
#[derive(Debug)]
pub struct QwenAudioSTTProvider {
    config: QwenAudioSTTConfig,
    service: Service,
}

impl QwenAudioSTTProvider {
    /// # Errors
    /// Refuses invalid credentials, addresses and recognition settings.
    pub fn new(config: QwenAudioSTTConfig) -> Result<Self> {
        config.check()?;
        let service = Service::new(
            NAME,
            &config.api_key,
            &config.region,
            config.base_url.as_deref(),
            config.connect_timeout_s,
            config.timeout_s,
        )?;
        Ok(Self { config, service })
    }
}

impl SttProvider for QwenAudioSTTProvider {
    fn name(&self) -> &'static str {
        NAME
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        true
    }
    fn supports_diarization(&self) -> bool {
        self.config.diarize
    }
    fn keeps_stream_across_turns(&self) -> bool {
        true
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let body = recording::request(&self.config, audio, language)?;
            let answer = self.service.post(recording::PATH, &body).await?;
            transcript::recording(&answer, self.config.diarize)
        })
    }

    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        recognize(
            packets::packets(audio),
            Session {
                provider: self,
                language,
                labelled: self.config.labelled(language),
                task: Task::new(NAME),
            },
        )
    }
}

/// The samples of a mono or stereo PCM16 chunk, at its own rate.
fn mono(chunk: AudioChunk) -> Result<bytes::Bytes> {
    let rate = chunk.sample_rate;
    linear_mono_pcm16(chunk, rate, PCM_LIMIT).map_err(|_| {
        QwenAudioInputError("Qwen Audio expects complete mono or stereo PCM16 frames").into()
    })
}

struct Session<'a> {
    provider: &'a QwenAudioSTTProvider,
    language: Option<&'a str>,
    labelled: bool,
    task: Task,
}

impl Wire for Session<'_> {
    async fn open(&self, rate: u32) -> Result<Socket> {
        let config = &self.provider.config;
        let mut input = json!({});
        if let Some(context) = config.context_message() {
            input = json!({"context": [context]});
        }
        let job = Job {
            task: "asr",
            function: "recognition",
            model: config.streaming_model.clone(),
            parameters: config.streaming(rate, self.language)?,
            input,
        };
        self.task.start(&self.provider.service, &job).await
    }

    fn audio(&self, chunk: AudioChunk) -> Message {
        Message::Binary(chunk.data)
    }

    fn finish(&self) -> Value {
        self.task.finish()
    }

    fn receive(&mut self, event: &Value) -> Result<(Option<TranscriptionResult>, bool)> {
        Ok(match self.task.read(event)? {
            Event::Result(payload) => (
                transcript::sentence(payload, self.provider.config.diarize, self.labelled),
                false,
            ),
            Event::Finished => (None, true),
            Event::Started | Event::Other => (None, false),
        })
    }
}
