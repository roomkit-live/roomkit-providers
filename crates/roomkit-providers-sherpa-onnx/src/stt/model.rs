//! Open a trusted streaming transducer export and verify its files before native loading.
use super::config::SherpaOnnxSttConfig;
use roomkit::ChannelError;
use serde::Deserialize;
use sherpa_onnx::{
    OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig, OnlineTransducerModelConfig,
};
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModelFile {
    path: PathBuf,
    sha256: String,
}

impl ModelFile {
    fn verified(&self, dir: &Path) -> Result<String, ChannelError> {
        crate::model_file::verified(&dir.join(&self.path), &self.sha256)
    }
}

/// Verify the four files of an export and describe them to the native library.
pub(crate) fn transducer(
    dir: &Path,
    config: &SherpaOnnxSttConfig,
) -> Result<OnlineModelConfig, ChannelError> {
    Ok(OnlineModelConfig {
        transducer: OnlineTransducerModelConfig {
            encoder: Some(config.encoder.verified(dir)?),
            decoder: Some(config.decoder.verified(dir)?),
            joiner: Some(config.joiner.verified(dir)?),
        },
        tokens: Some(config.tokens.verified(dir)?),
        num_threads: 2,
        ..Default::default()
    })
}

pub(super) fn load(
    dir: &Path,
    config: &SherpaOnnxSttConfig,
) -> Result<OnlineRecognizer, ChannelError> {
    let recognizer = OnlineRecognizerConfig {
        model_config: transducer(dir, config)?,
        decoding_method: Some("greedy_search".into()),
        enable_endpoint: true,
        rule1_min_trailing_silence: 2.4,
        rule2_min_trailing_silence: 1.2,
        rule3_min_utterance_length: 20.0,
        ..Default::default()
    };
    OnlineRecognizer::create(&recognizer)
        .ok_or_else(|| format!("cannot open {} STT", config.name()).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_unrelated_file_is_rejected_before_native_loading() {
        let file = ModelFile {
            path: "Cargo.toml".into(),
            sha256: "00".repeat(32),
        };
        let error = file
            .verified(Path::new(env!("CARGO_MANIFEST_DIR")))
            .unwrap_err();
        assert!(error.to_string().contains("SHA-256 mismatch"));
    }
}
