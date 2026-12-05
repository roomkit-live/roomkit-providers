//! Open a trusted streaming transducer export and verify its files before native loading.
use super::config::SherpaOnnxSttConfig;
use roomkit::ChannelError;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sherpa_onnx::{
    OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig, OnlineTransducerModelConfig,
};
use std::{
    fmt::Write,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModelFile {
    path: PathBuf,
    sha256: String,
}

impl ModelFile {
    fn verified(&self, dir: &Path) -> Result<String, ChannelError> {
        let file = dir.join(&self.path);
        let path = file
            .canonicalize()
            .map_err(|e| format!("cannot open {}: {e}", file.display()))?;
        let mut file = File::open(&path)?;
        let mut digest = Sha256::new();
        let mut buf = [0; 8192];
        loop {
            let count = file.read(&mut buf)?;
            if count == 0 {
                break;
            }
            digest.update(buf.get(..count).ok_or("invalid model read size")?);
        }
        let mut actual = String::with_capacity(64);
        for byte in digest.finalize() {
            write!(actual, "{byte:02x}")?;
        }
        if !actual.eq_ignore_ascii_case(&self.sha256) {
            return Err(format!("SHA-256 mismatch for {}", path.display()).into());
        }
        path.into_os_string()
            .into_string()
            .map_err(|_| "sherpa-onnx needs a UTF-8 model path".into())
    }
}

pub(super) fn load(
    dir: &Path,
    config: &SherpaOnnxSttConfig,
) -> Result<OnlineRecognizer, ChannelError> {
    let model_config = OnlineModelConfig {
        transducer: OnlineTransducerModelConfig {
            encoder: Some(config.encoder.verified(dir)?),
            decoder: Some(config.decoder.verified(dir)?),
            joiner: Some(config.joiner.verified(dir)?),
        },
        tokens: Some(config.tokens.verified(dir)?),
        num_threads: 2,
        ..Default::default()
    };
    let recognizer = OnlineRecognizerConfig {
        model_config,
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
