//! Local MLX Audio speech recognition for RoomKit.
//!
//! One worker holds one model. Both Rust and Python clients submit complete
//! passages, including any prefixes selected by RoomKit's streaming adapter.

mod worker;

use bytes::Bytes;
use roomkit::voice::{SttAudio, SttProvider, TranscriptionResult, VoiceFuture};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use worker::Worker;

/// Options for a Cohere Transcribe 2 or Nano MLX conversion.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MlxAudioSttOptions {
    /// Default language code or "auto" for detection.
    pub language: String,
    /// "clean" for normalized text or "verbatim" to retain disfluencies.
    pub transcript_mode: String,
    /// Maximum decoder tokens per passage.
    pub max_tokens: u32,
    /// Deadline in seconds for loading or decoding in the worker.
    pub timeout_seconds: u32,
}

impl Default for MlxAudioSttOptions {
    fn default() -> Self {
        Self {
            language: "auto".into(),
            transcript_mode: "clean".into(),
            max_tokens: 256,
            timeout_seconds: 60,
        }
    }
}

/// Errors never include audio, model output or the worker's diagnostics.
#[derive(Debug, thiserror::Error)]
pub enum MlxAudioError {
    /// Invalid options or deployment paths.
    #[error("invalid MLX Audio setting: {0}")]
    Configuration(&'static str),
    /// A language the checkpoint cannot decode.
    #[error("unsupported Cohere Transcribe 2 language")]
    Language,
    /// Invalid audio is rejected before starting the worker.
    #[error("MLX Audio expects up to 30 seconds of mono 16 kHz PCM16")]
    Audio,
    /// This provider was closed.
    #[error("the MLX Audio recognizer is closed")]
    Closed,
    /// Worker unavailable or invalid response.
    #[error("MLX Audio worker failed: {0}")]
    Worker(&'static str),
    /// A stalled process is discarded so the next call can restart it.
    #[error("MLX Audio worker timed out")]
    Timeout,
}

#[derive(Debug)]
struct Config {
    model: PathBuf,
    python: PathBuf,
    options: MlxAudioSttOptions,
    word_timestamps: bool,
}

#[derive(Debug, Default)]
struct State {
    worker: Option<Worker>,
    closed: bool,
}

/// A local recognizer backed by an isolated, persistent MLX Audio interpreter.
#[derive(Debug)]
pub struct MlxAudioSttProvider {
    config: Arc<Config>,
    state: Arc<Mutex<State>>,
}

impl MlxAudioSttProvider {
    /// Configure local model files and the interpreter with MLX Audio installed.
    /// Loading starts at warmup or the first nonempty passage.
    ///
    /// # Errors
    /// Returns a configuration error for invalid paths, language or generation settings.
    pub fn new(
        model_dir: PathBuf,
        python_executable: PathBuf,
        options: MlxAudioSttOptions,
    ) -> Result<Self, MlxAudioError> {
        Self::new_with_word_timestamps(model_dir, python_executable, options, false)
    }

    /// Configure optional word boundaries in seconds from each passage's start.
    /// Keeps existing struct literals and the untimed constructor compatible.
    ///
    /// # Errors
    /// Returns the same configuration errors as [`Self::new`].
    pub fn new_with_word_timestamps(
        model_dir: PathBuf,
        python_executable: PathBuf,
        options: MlxAudioSttOptions,
        word_timestamps: bool,
    ) -> Result<Self, MlxAudioError> {
        if model_dir.as_os_str().is_empty() || !python_executable.is_absolute() {
            return Err(MlxAudioError::Configuration(
                "model directory and absolute Python executable required",
            ));
        }
        language(&options.language)?;
        if !matches!(options.transcript_mode.as_str(), "clean" | "verbatim") {
            return Err(MlxAudioError::Configuration(
                "transcript_mode must be clean or verbatim",
            ));
        }
        if !(1..=1024).contains(&options.max_tokens) || options.timeout_seconds == 0 {
            return Err(MlxAudioError::Configuration(
                "expected 1 to 1024 tokens and a positive timeout",
            ));
        }
        Ok(Self {
            config: Arc::new(Config {
                model: model_dir,
                python: python_executable,
                options,
                word_timestamps,
            }),
            state: Arc::default(),
        })
    }

    async fn run(
        &self,
        request: Option<(Bytes, String)>,
    ) -> Result<TranscriptionResult, MlxAudioError> {
        let mut state = Arc::clone(&self.state).lock_owned().await;
        if state.closed {
            return Err(MlxAudioError::Closed);
        }
        if request.as_ref().is_some_and(|(pcm, _)| pcm.is_empty()) {
            return Ok(TranscriptionResult::new(""));
        }
        let config = Arc::clone(&self.config);
        // Acquire the slot before spawning. A cancelled queued request never runs.
        // Once bytes are sent, finish reading their reply even when the preview
        // is cancelled at EOF, so a final never receives an earlier answer.
        tokio::spawn(async move {
            let deadline = Duration::from_secs(u64::from(config.options.timeout_seconds));
            let mut worker = match state.worker.take() {
                Some(worker) => worker,
                None => tokio::time::timeout(deadline, Worker::start(&config))
                    .await
                    .map_err(|_| MlxAudioError::Timeout)??,
            };
            let result = if let Some((pcm, language)) = request {
                tokio::time::timeout(deadline, worker.decode(&pcm, &language))
                    .await
                    .map_err(|_| MlxAudioError::Timeout)??
            } else {
                TranscriptionResult::new("")
            };
            state.worker = Some(worker);
            Ok(result)
        })
        .await
        .map_err(|_| MlxAudioError::Worker("runtime stopped"))?
    }
}

fn language(code: &str) -> Result<String, MlxAudioError> {
    let code = code
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match code.as_str() {
        "multi" | "auto" => Ok("auto".into()),
        "ar" | "de" | "el" | "en" | "es" | "fr" | "it" | "ja" | "ko" | "nl" | "pl" | "pt"
        | "vi" | "zh" => Ok(code),
        _ => Err(MlxAudioError::Language),
    }
}

fn samples(audio: SttAudio) -> Result<Bytes, MlxAudioError> {
    let data = match audio {
        SttAudio::Chunk(c)
            if c.sample_rate == 16000
                && c.channels == 1
                && matches!(c.format.as_str(), "pcm" | "pcm_s16le") =>
        {
            c.data
        }
        SttAudio::Frame(f) if f.sample_rate == 16000 && f.channels == 1 && f.sample_width == 2 => {
            f.data
        }
        SttAudio::Chunk(_) | SttAudio::Frame(_) | SttAudio::Content(_) => {
            return Err(MlxAudioError::Audio);
        }
    };
    if data.len() > 30 * 16000 * 2 || !data.len().is_multiple_of(2) {
        return Err(MlxAudioError::Audio);
    }
    Ok(data)
}

impl SttProvider for MlxAudioSttProvider {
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
            let code = language(requested.unwrap_or(&self.config.options.language))?;
            Ok(self.run(Some((samples(audio)?, code))).await?)
        })
    }

    fn warmup(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            self.run(None).await?;
            Ok(())
        })
    }

    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            state.closed = true;
            if let Some(worker) = state.worker.take() {
                worker.stop().await?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::voice::{AudioChunk, AudioFrame, AudioFrameOptions};

    fn recognizer(options: MlxAudioSttOptions) -> Result<MlxAudioSttProvider, MlxAudioError> {
        MlxAudioSttProvider::new("weights".into(), std::env::current_exe().unwrap(), options)
    }

    #[test]
    fn uses_the_shared_streaming_adapter() {
        use roomkit::voice::{StreamingSttAdapter, StreamingSttAdapterOptions};
        let provider = recognizer(MlxAudioSttOptions::default()).unwrap();
        assert!(!provider.supports_streaming());
        assert!(provider.supports_batch_previews());
        let adapter =
            StreamingSttAdapter::new(Arc::new(provider), StreamingSttAdapterOptions::default())
                .unwrap();
        assert!(adapter.supports_streaming());
        assert!(adapter.requires_stream_end());
        assert!(adapter.supports_language_override());
    }

    #[test]
    fn defaults_and_language_overrides() {
        let options = MlxAudioSttOptions::default();
        assert!(!recognizer(options.clone()).unwrap().config.word_timestamps);
        let old_literal = MlxAudioSttOptions {
            language: "fr".into(),
            transcript_mode: "verbatim".into(),
            max_tokens: 256,
            timeout_seconds: 60,
        };
        let timed = MlxAudioSttProvider::new_with_word_timestamps(
            "model".into(),
            std::env::current_exe().unwrap(),
            old_literal,
            true,
        )
        .unwrap();
        assert!(timed.config.word_timestamps);
        assert_eq!(options.language, "auto");
        assert_eq!(options.transcript_mode, "clean");
        assert_eq!((options.max_tokens, options.timeout_seconds), (256, 60));
        for (code, expected) in [("multi", "auto"), ("fr-CA", "fr"), ("PT_br", "pt")] {
            assert_eq!(language(code).unwrap(), expected);
        }
        assert!(language("unknown").is_err());
        assert!(
            recognizer(MlxAudioSttOptions {
                timeout_seconds: 0,
                ..options.clone()
            })
            .is_err()
        );
        assert!(
            recognizer(MlxAudioSttOptions {
                max_tokens: 0,
                ..options.clone()
            })
            .is_err()
        );
        assert!(
            recognizer(MlxAudioSttOptions {
                transcript_mode: "unknown".into(),
                ..options
            })
            .is_err()
        );
    }

    #[test]
    fn accepts_only_complete_mono_pcm16_at_16khz() {
        let chunk = AudioChunk::new(Bytes::from_static(&[0, 1]));
        for invalid in [
            AudioChunk {
                channels: 2,
                ..chunk.clone()
            },
            AudioChunk {
                sample_rate: 8000,
                ..chunk.clone()
            },
            AudioChunk {
                format: "opus".into(),
                ..chunk.clone()
            },
            AudioChunk::new(Bytes::from_static(&[1])),
            AudioChunk::new(vec![0; 960_002].into()),
        ] {
            assert!(matches!(
                samples(SttAudio::Chunk(invalid)),
                Err(MlxAudioError::Audio)
            ));
        }
        let frame = AudioFrame::new(chunk.data.clone(), AudioFrameOptions::default()).unwrap();
        assert_eq!(samples(SttAudio::Frame(frame)).unwrap(), chunk.data);
        assert_eq!(samples(SttAudio::Chunk(chunk)).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn empty_audio_and_invalid_language_do_not_start_python() {
        let provider = recognizer(MlxAudioSttOptions::default()).unwrap();
        assert!(provider.supports_language_override());
        assert!(!provider.supports_streaming());
        let empty = SttAudio::Chunk(AudioChunk::new(Bytes::new()));
        let result = provider
            .transcribe(empty.clone(), Some("fr"))
            .await
            .unwrap();
        assert!(result.text.is_empty() && result.is_final && result.language.is_none());
        assert!(
            provider
                .transcribe(empty.clone(), Some("unknown"))
                .await
                .is_err()
        );
        assert!(provider.state.lock().await.worker.is_none());
        provider.close().await.unwrap();
        provider.close().await.unwrap();
        assert!(provider.transcribe(empty, None).await.is_err());
    }
}
