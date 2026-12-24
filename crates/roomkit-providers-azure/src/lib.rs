//! Microsoft Azure MAI recognition and Speech synthesis.
mod synthesis;
pub use synthesis::{AzureSpeechTTSConfig, AzureSpeechTTSProvider};
mod config;
mod events;
mod wire;

pub use config::AzureMAISTTConfig;
pub use events::AzureMAISTTError;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{
        AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture,
        pipeline::{ResamplerProvider, SincResamplerProvider},
    },
};
use roomkit_providers_speech::Audio;
use std::fmt;
use tokio::sync::watch;
use url::Url;

type Result<T> = std::result::Result<T, ChannelError>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult>>;

/// An unsupported language or audio format supplied by the caller.
#[derive(Debug, Clone, Copy)]
pub struct AzureMAIInputError(&'static str);

impl fmt::Display for AzureMAIInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for AzureMAIInputError {}

/// One authenticated Azure WebSocket per utterance, opened on the first audio.
pub struct AzureMAISTTProvider {
    config: AzureMAISTTConfig,
    url: Url,
    stop: watch::Sender<bool>,
}

impl fmt::Debug for AzureMAISTTProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AzureMAISTTProvider")
            .finish_non_exhaustive()
    }
}

impl AzureMAISTTProvider {
    /// # Errors
    /// Refuses invalid resource URLs, credentials, language hints and timeouts.
    pub fn new(config: AzureMAISTTConfig) -> Result<Self> {
        let url = config.socket_url()?;
        Ok(Self {
            config,
            url,
            stop: watch::channel(false).0,
        })
    }
}

fn recording(audio: SttAudio) -> Result<AudioChunk> {
    match audio {
        SttAudio::Chunk(chunk) => Ok(chunk),
        SttAudio::Frame(frame) => {
            // Frames are complete recordings. Normalize widths before mapping
            // them to the same 16 kHz mono stream used by the Python SDK.
            let frame = SincResamplerProvider::default()
                .resample(&frame, frame.sample_rate, 1, 2, "clip")
                .map_err(|_| AzureMAIInputError("invalid Azure PCM frame"))?;
            Ok(AudioChunk {
                sample_rate: frame.sample_rate,
                ..AudioChunk::new(frame.data)
            })
        }
        SttAudio::Content(_) => Err(AzureMAIInputError("Azure MAI requires decoded PCM").into()),
    }
}

impl SttProvider for AzureMAISTTProvider {
    fn name(&self) -> &'static str {
        "AzureMAISTT"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_language_override(&self) -> bool {
        true
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let rate = matches!(audio, SttAudio::Frame(_)).then_some(16_000);
            let chunks = stream::iter([Ok(recording(audio)?)]).boxed();
            let mut results = wire::recognize(self, chunks, language, rate);
            while let Some(item) = results.try_next().await? {
                if item.is_final {
                    return Ok(item);
                }
            }
            Ok(TranscriptionResult::new(""))
        })
    }

    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        wire::recognize(self, audio, language, None)
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async {
            self.stop.send_replace(true);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
