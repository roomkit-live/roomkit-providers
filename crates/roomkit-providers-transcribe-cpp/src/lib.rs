//! In-process speech recognition with transcribe.cpp and local Cohere GGUFs.

mod engine;

use bytes::Bytes;
use engine::Engine;
use roomkit::voice::{SttAudio, SttProvider, TranscriptionResult, VoiceFuture};
use serde::Deserialize;
use std::path::PathBuf;
use transcribe_cpp::{Backend, RunOptions, TimestampKind, TranscriptStyle};

/// Inference settings shared by Rust and Python.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TranscribeCppSttOptions {
    /// "auto" selects an available device with CPU fallback. Explicit choices are strict.
    pub backend: String,
    /// Language hint, or "auto" for automatic detection.
    pub language: String,
    /// "clean" removes disfluencies. "verbatim" retains them.
    pub transcript_mode: String,
}

impl Default for TranscribeCppSttOptions {
    fn default() -> Self {
        Self {
            backend: "auto".into(),
            language: "auto".into(),
            transcript_mode: "clean".into(),
        }
    }
}

/// Provider failures omit local paths, native diagnostics and partial transcripts.
#[derive(Debug, thiserror::Error)]
pub enum TranscribeCppError {
    /// An invalid model path or option.
    #[error("invalid transcribe.cpp setting: {0}")]
    Configuration(&'static str),
    /// An unsupported language hint.
    #[error("unsupported Cohere Transcribe 2 language")]
    Language,
    /// Audio outside the recognizer's input contract.
    #[error("transcribe.cpp expects at least 20 ms of mono 16 kHz PCM16")]
    Audio,
    /// The library or host cannot supply the requested device.
    #[error("transcribe.cpp backend unavailable: check the build features and driver")]
    Backend,
    /// The weights could not be opened or do not belong to this model family.
    #[error("cannot load a local Cohere Transcribe 2 or Nano GGUF for transcribe.cpp")]
    Model,
    /// The native decoder could not return a complete transcript.
    #[error("transcribe.cpp transcription failed")]
    Inference,
    /// The recognizer was closed.
    #[error("the transcribe.cpp recognizer is closed")]
    Closed,
}

/// A single embedded model and session, shared by successive utterances.
#[derive(Debug)]
pub struct TranscribeCppSttProvider {
    engine: Engine,
    options: RunOptions,
}

impl TranscribeCppSttProvider {
    /// Configure a local transcribe.cpp GGUF. Loading starts on warmup or first speech.
    ///
    /// # Errors
    /// Returns an error for an empty path, unknown backend, language or transcript mode.
    pub fn new(
        model_path: PathBuf,
        options: &TranscribeCppSttOptions,
    ) -> Result<Self, TranscribeCppError> {
        use TranscribeCppError::Configuration;
        if model_path.as_os_str().is_empty() {
            return Err(Configuration("a local model path is required"));
        }
        let backend = match options.backend.as_str() {
            "auto" => Backend::Auto,
            "cpu" => Backend::Cpu,
            "vulkan" => Backend::Vulkan,
            "metal" => Backend::Metal,
            "cuda" => Backend::Cuda,
            _ => {
                return Err(Configuration(
                    "backend must be auto, cpu, vulkan, metal or cuda",
                ));
            }
        };
        let transcript_style = match options.transcript_mode.as_str() {
            "clean" => TranscriptStyle::Clean,
            "verbatim" => TranscriptStyle::Verbatim,
            _ => return Err(Configuration("transcript_mode must be clean or verbatim")),
        };
        Ok(Self {
            engine: Engine::new(model_path, backend),
            options: RunOptions {
                language: language(&options.language)?,
                transcript_style,
                timestamps: TimestampKind::None,
                ..Default::default()
            },
        })
    }

    fn request(&self, requested: Option<&str>) -> Result<RunOptions, TranscribeCppError> {
        let mut options = self.options.clone();
        if let Some(code) = requested {
            options.language = language(code)?;
        }
        Ok(options)
    }
}

fn language(code: &str) -> Result<Option<String>, TranscribeCppError> {
    let code = code
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match code.as_str() {
        "multi" | "auto" => Ok(None),
        "ar" | "de" | "el" | "en" | "es" | "fr" | "it" | "ja" | "ko" | "nl" | "pl" | "pt"
        | "vi" | "zh" => Ok(Some(code)),
        _ => Err(TranscribeCppError::Language),
    }
}

fn pcm(audio: SttAudio) -> Result<Bytes, TranscribeCppError> {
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
            return Err(TranscribeCppError::Audio);
        }
    };
    // Cohere's frontend needs two 10 ms frame hops. The C API takes a signed sample count.
    if !data.is_empty()
        && (!data.len().is_multiple_of(2) || !(320..=i32::MAX as usize).contains(&(data.len() / 2)))
    {
        return Err(TranscribeCppError::Audio);
    }
    Ok(data)
}

impl SttProvider for TranscribeCppSttProvider {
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
            let options = self.request(requested)?;
            let text = self.engine.run(Some(pcm(audio)?), options).await?;
            Ok(TranscriptionResult::new(text))
        })
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.engine.run(None, self.options.clone()).await?;
            Ok(())
        })
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.engine.close().await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
