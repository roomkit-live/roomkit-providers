//! In-process speech recognition and wake phrases with the `TinyASR` models.
mod engine;
mod wake;

use bytes::Bytes;
use engine::Engine;
use roomkit::voice::{SttAudio, SttProvider, TranscriptionResult, VoiceFuture};
use serde::Deserialize;
use std::path::PathBuf;

pub use wake::{TinyAsrWakeWordConfig, TinyAsrWakeWordDetector};

/// Name of the voice activity model, next to every pack of languages.
const VAD_FILE: &str = "silero_vad.onnx";

/// Recognition settings shared by Rust and Python.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TinyAsrSttOptions {
    /// The spoken language, one of those of the pack. The recognizer does not detect it.
    pub language: String,
    /// CPU threads that share one recognition.
    pub threads: usize,
}

impl Default for TinyAsrSttOptions {
    fn default() -> Self {
        Self {
            language: "fr".into(),
            threads: 4,
        }
    }
}

/// Provider failures omit local paths and partial transcripts.
#[derive(Debug, thiserror::Error)]
pub enum TinyAsrError {
    /// An invalid model path or option.
    #[error("invalid TinyASR setting: {0}")]
    Configuration(&'static str),
    /// A language the pack does not hold.
    #[error("this TinyASR pack recognizes {0} only")]
    Language(String),
    /// Audio outside the recognizer's input contract.
    #[error("TinyASR expects mono 16 kHz PCM16")]
    Audio,
    /// The weights could not be opened.
    #[error("cannot load a TinyASR pack with silero_vad.onnx next to it")]
    Model,
    /// The recognizer stopped before a complete transcript.
    #[error("TinyASR transcription failed")]
    Inference,
    /// The recognizer was closed.
    #[error("the TinyASR recognizer is closed")]
    Closed,
}

/// One pack of languages on CPU, shared by the utterances of every stream.
#[derive(Debug)]
pub struct TinyAsrSttProvider {
    engine: Engine,
    language: String,
}

impl TinyAsrSttProvider {
    /// Configure a decompressed `.tzf` pack, with `silero_vad.onnx` in the same
    /// directory. Loading starts on warmup or first speech.
    ///
    /// # Errors
    /// Returns an error for an empty path, no language or an invalid number of threads.
    pub fn new(model_path: PathBuf, options: &TinyAsrSttOptions) -> Result<Self, TinyAsrError> {
        use TinyAsrError::Configuration;
        if model_path.as_os_str().is_empty() {
            return Err(Configuration("a local model path is required"));
        }
        if !(1..=64).contains(&options.threads) {
            return Err(Configuration("threads must be between 1 and 64"));
        }
        let language = base(&options.language).ok_or(Configuration(
            "name the spoken language: it is not detected",
        ))?;
        Ok(Self {
            engine: Engine::new(model_path, options.threads),
            language,
        })
    }
}

/// The base language of a tag. None when it asks for detection.
fn base(tag: &str) -> Option<String> {
    let code = tag.split(['-', '_']).next().unwrap_or_default();
    let code = code.to_ascii_lowercase();
    (!matches!(code.as_str(), "" | "auto" | "multi")).then_some(code)
}

fn pcm(audio: SttAudio) -> Result<Bytes, TinyAsrError> {
    let data = match audio {
        SttAudio::Frame(f) if (f.sample_rate, f.channels, f.sample_width) == (16_000, 1, 2) => {
            f.data
        }
        SttAudio::Chunk(c)
            if (c.sample_rate, c.channels) == (16_000, 1)
                && matches!(c.format.as_str(), "pcm_s16le" | "pcm") =>
        {
            c.data
        }
        SttAudio::Content(_) | SttAudio::Chunk(_) | SttAudio::Frame(_) => {
            return Err(TinyAsrError::Audio);
        }
    };
    if data.len().is_multiple_of(2) {
        Ok(data)
    } else {
        Err(TinyAsrError::Audio)
    }
}

impl SttProvider for TinyAsrSttProvider {
    fn supports_batch_previews(&self) -> bool {
        true
    }

    fn supports_language_override(&self) -> bool {
        true
    }

    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        requested: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            let language = requested.and_then(base);
            let language = language.unwrap_or_else(|| self.language.clone());
            let text = self.engine.transcribe(pcm(audio)?, language).await?;
            Ok(TranscriptionResult::new(text))
        })
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.engine.warmup(self.language.clone()).await?;
            Ok(())
        })
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.engine.close().await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
