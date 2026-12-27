//! Single-utterance Rime speech recognition for RoomKit.
//! Send one utterance at a time, with a local VAD or explicit end of input.
mod realtime;
pub use realtime::{RimeRealtimeConfig, RimeRealtimeProvider};
mod synthesis;
pub use synthesis::{RimeTTSConfig, RimeTTSProvider};
mod audio;
mod config;
mod wire;

pub use config::RimeSTTConfig;
use futures_util::{
    StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use std::fmt;
use tokio::sync::watch;

type Result<T> = std::result::Result<T, ChannelError>;
type Audio<'a> = BoxStream<'a, Result<AudioChunk>>;
type Results<'a> = BoxStream<'a, Result<TranscriptionResult>>;

/// Invalid local audio or a language that cannot be requested in the configured mode.
#[derive(Debug, Clone, Copy)]
pub struct RimeInputError(&'static str);

impl fmt::Display for RimeInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for RimeInputError {}

/// Service-level failure, without the server message, audio or credentials.
#[derive(Debug)]
pub struct RimeSTTError {
    /// Protocol error category.
    pub kind: &'static str,
    /// Server-provided correlation ID, when available.
    pub request_id: Option<String>,
}

impl RimeSTTError {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            request_id: None,
        }
    }

    /// Whether the same utterance can be retried without changing the request.
    #[must_use]
    pub fn retryable(&self) -> bool {
        matches!(self.kind, "unavailable" | "timeout" | "internal")
    }
}
impl fmt::Display for RimeSTTError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Rime transcription failed ({})", self.kind)
    }
}
impl std::error::Error for RimeSTTError {}

/// One authenticated WebSocket per utterance. Concurrent utterances are independent.
#[derive(Debug)]
pub struct RimeSTTProvider {
    config: RimeSTTConfig,
    stop: watch::Sender<bool>,
}

impl RimeSTTProvider {
    /// # Errors
    /// Rejects an invalid endpoint, key, language, mode, context or timeout.
    pub fn new(config: RimeSTTConfig) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            stop: watch::channel(false).0,
        })
    }
}

impl SttProvider for RimeSTTProvider {
    fn name(&self) -> &'static str {
        "RimeSTT"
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
            // Reject invalid recordings before the first network request.
            let data = audio::convert(audio::recording(audio)?, audio::LIMIT)?;
            let chunks = stream::iter([Ok(AudioChunk::new(data))]).boxed();
            let mut results = self.transcribe_stream(chunks, language);
            while let Some(result) = results.try_next().await? {
                if result.is_final {
                    return Ok(result);
                }
            }
            Err(RimeSTTError::new("incomplete").into())
        })
    }
    fn transcribe_stream<'a>(&'a self, audio: Audio<'a>, language: Option<&'a str>) -> Results<'a> {
        wire::recognize(&self.config, audio, language, self.stop.subscribe())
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
