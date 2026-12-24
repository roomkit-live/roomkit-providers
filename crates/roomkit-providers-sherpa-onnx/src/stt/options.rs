//! Settings for a local export, independent of how the runtime is installed.
#[cfg(feature = "linked")]
use super::SherpaOnnxSttConfig;
use roomkit::ChannelError;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Model family of a local recognizer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SherpaOnnxSttMode {
    /// Streaming unless an offline model type is supplied.
    #[default]
    Transducer,
    /// Offline Whisper.
    Whisper,
    /// Offline Moonshine v2 with a merged decoder.
    Moonshine,
    /// Offline Qwen3-ASR with a convolutional frontend and tokenizer directory.
    #[serde(rename = "qwen3_asr")]
    Qwen3Asr,
}

/// Paths to trusted local files and recognizer options. No model is downloaded.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SherpaOnnxSttOptions {
    /// Model family.
    pub mode: SherpaOnnxSttMode,
    /// Token table for recognizers other than Qwen3-ASR.
    pub tokens: String,
    /// Encoder graph.
    pub encoder: String,
    /// Decoder graph.
    pub decoder: String,
    /// Joiner graph for transducers.
    pub joiner: String,
    /// A nonempty transducer hint (e.g. `nemo_transducer`) selects batch decoding.
    pub model_type: String,
    /// Qwen3-ASR convolutional frontend graph.
    pub conv_frontend: String,
    /// Qwen3-ASR tokenizer directory.
    pub tokenizer: String,
    /// Whisper or Qwen3-ASR language, empty for automatic detection.
    pub language: String,
    /// Optional language prompt for an online model, overridable per stream.
    pub stream_language: String,
    /// Whisper transcription or translation.
    pub task: String,
    /// Model feature sample rate in Hz.
    pub sample_rate: i32,
    /// CPU inference threads.
    pub num_threads: i32,
    /// ONNX execution provider supplied by the installed runtime.
    pub provider: String,
    /// Whether the online model ends utterances.
    pub enable_endpoint_detection: bool,
    /// Silence threshold without decoded words, in seconds.
    pub rule1_min_trailing_silence: f32,
    /// Silence threshold with decoded words, in seconds.
    pub rule2_min_trailing_silence: f32,
    /// Maximum utterance length in seconds.
    pub rule3_min_utterance_length: f32,
    /// Silence fed before finishing a streaming transducer.
    pub tail_padding_s: f64,
}

impl Default for SherpaOnnxSttOptions {
    fn default() -> Self {
        Self {
            mode: SherpaOnnxSttMode::Transducer,
            tokens: String::new(),
            encoder: String::new(),
            decoder: String::new(),
            joiner: String::new(),
            model_type: String::new(),
            conv_frontend: String::new(),
            tokenizer: String::new(),
            language: "en".into(),
            stream_language: String::new(),
            task: "transcribe".into(),
            sample_rate: 16_000,
            num_threads: 2,
            provider: "cpu".into(),
            enable_endpoint_detection: true,
            rule1_min_trailing_silence: 2.4,
            rule2_min_trailing_silence: 1.2,
            rule3_min_utterance_length: 20.0,
            tail_padding_s: 0.66,
        }
    }
}

impl SherpaOnnxSttOptions {
    pub(crate) fn online(&self) -> bool {
        self.mode == SherpaOnnxSttMode::Transducer && self.model_type.is_empty()
    }

    pub(super) fn validate(&self) -> Result<(), ChannelError> {
        if self.num_threads <= 0
            || self.sample_rate <= 0
            || !matches!(self.provider.as_str(), "cpu" | "cuda")
            || !matches!(self.task.as_str(), "transcribe" | "translate")
            || !self.tail_padding_s.is_finite()
            || self.tail_padding_s < 0.0
            || [
                self.rule1_min_trailing_silence,
                self.rule2_min_trailing_silence,
                self.rule3_min_utterance_length,
            ]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.0)
        {
            return Err("invalid Sherpa-ONNX recognition settings".into());
        }
        self.passage_language(None)?;
        Ok(())
    }

    pub(super) fn passage_language(
        &self,
        hint: Option<&str>,
    ) -> Result<Option<&'static str>, ChannelError> {
        if self.mode == SherpaOnnxSttMode::Qwen3Asr {
            return super::qwen3::language(hint.unwrap_or(&self.language));
        }
        Ok(None)
    }

    pub(crate) fn check_files(&self) -> Result<(), ChannelError> {
        check_file("encoder", Path::new(&self.encoder))?;
        check_file("decoder", Path::new(&self.decoder))?;
        if self.mode == SherpaOnnxSttMode::Qwen3Asr {
            check_file("conv_frontend", Path::new(&self.conv_frontend))?;
            let directory = Path::new(&self.tokenizer);
            if !directory.is_dir() {
                return Err("missing Sherpa-ONNX tokenizer directory".into());
            }
            for file in ["vocab.json", "merges.txt", "tokenizer_config.json"] {
                check_file(file, &directory.join(file))?;
            }
            return Ok(());
        }
        check_file("tokens", Path::new(&self.tokens))?;
        if self.mode == SherpaOnnxSttMode::Transducer {
            check_file("joiner", Path::new(&self.joiner))?;
        }
        Ok(())
    }

    #[cfg(feature = "linked")]
    pub(super) fn verified(config: &SherpaOnnxSttConfig, dir: &Path) -> Result<Self, ChannelError> {
        Ok(Self {
            encoder: config.encoder.verified(dir)?,
            decoder: config.decoder.verified(dir)?,
            joiner: config.joiner.verified(dir)?,
            tokens: config.tokens.verified(dir)?,
            stream_language: if config.language.per_stream() {
                config.language().into()
            } else {
                String::new()
            },
            tail_padding_s: f64::from(config.tail_padding_ms) / 1000.0,
            ..Self::default()
        })
    }
}

fn check_file(name: &str, path: &Path) -> Result<(), ChannelError> {
    if !path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Err(format!("missing or empty Sherpa-ONNX {name} file").into());
    }
    Ok(())
}
