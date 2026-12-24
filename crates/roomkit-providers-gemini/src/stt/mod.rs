//! Standalone recognition over Gemini Live and the Interactions API.
mod config;
mod live;
mod recording;
mod request;
mod transcript;
mod upload;

pub use config::{GeminiSTTConfig, GeminiTranscribeConfig};
pub use live::GeminiTranscribeProvider;
pub use recording::{GeminiSTTProvider, Recording};
use roomkit::ChannelError;
use std::fmt;
pub use transcript::{Transcript, TranscriptSegment, TranscriptWord};
type Result<T> = std::result::Result<T, ChannelError>;

/// Safe to report without revealing credentials, remote messages or recordings.
#[derive(Debug)]
pub struct GeminiSTTError {
    /// HTTP status when available.
    pub status: Option<u16>,
    /// Whether a fresh request might succeed.
    pub retryable: bool,
    /// Local input validation failure.
    pub invalid: bool,
    message: &'static str,
}
impl fmt::Display for GeminiSTTError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for GeminiSTTError {}
fn invalid(message: &'static str) -> ChannelError {
    GeminiSTTError {
        status: None,
        retryable: false,
        invalid: true,
        message,
    }
    .into()
}
fn failed(message: &'static str, status: Option<u16>) -> ChannelError {
    GeminiSTTError {
        status,
        retryable: matches!(status, Some(408 | 429 | 500..=599)),
        invalid: false,
        message,
    }
    .into()
}
fn transport(_: impl fmt::Debug) -> ChannelError {
    GeminiSTTError {
        status: None,
        retryable: true,
        invalid: false,
        message: "Gemini transcription connection failed or timed out",
    }
    .into()
}

impl fmt::Debug for GeminiSTTProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiSTTProvider").finish_non_exhaustive()
    }
}

impl fmt::Debug for GeminiTranscribeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiTranscribeProvider")
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for GeminiSTTConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiSTTConfig").finish_non_exhaustive()
    }
}

impl fmt::Debug for GeminiTranscribeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiTranscribeConfig")
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Recording {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recording").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
