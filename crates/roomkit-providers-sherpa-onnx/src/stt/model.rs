//! The French streaming transducer from RoomKit's model catalog.
use roomkit::ChannelError;
use sha2::{Digest, Sha256};
use sherpa_onnx::{
    OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig, OnlineTransducerModelConfig,
};
use std::{fs::File, io::Read, path::Path};

const ENCODER: [u8; 32] = [
    0xe0, 0x2f, 0xac, 0xae, 0x1d, 0xaf, 0x6f, 0x1f, 0x13, 0xda, 0x67, 0xea, 0x3a, 0xce, 0x7c, 0x72,
    0x25, 0x16, 0xd0, 0x86, 0x8d, 0x17, 0x68, 0xd7, 0x8c, 0x05, 0x80, 0xbc, 0x22, 0xcc, 0x0c, 0x5b,
];
const DECODER: [u8; 32] = [
    0x6a, 0xed, 0x54, 0x75, 0x70, 0xe3, 0xab, 0x5a, 0xfc, 0x05, 0x42, 0x9a, 0x01, 0x7c, 0xed, 0xd3,
    0xa0, 0x56, 0xc1, 0x6d, 0xf3, 0xba, 0xa5, 0x70, 0x3f, 0x02, 0x46, 0x1c, 0xef, 0xa2, 0x5b, 0xac,
];
const JOINER: [u8; 32] = [
    0xa5, 0x1e, 0xec, 0x75, 0x9b, 0xcd, 0xca, 0xae, 0x26, 0x14, 0x68, 0x6f, 0xa2, 0xa8, 0xb5, 0x74,
    0x17, 0xb2, 0xd4, 0x20, 0xdd, 0x55, 0xa5, 0xa5, 0x55, 0x8b, 0x38, 0x8d, 0x35, 0xa9, 0xb2, 0xb6,
];
const TOKENS: [u8; 32] = [
    0xfe, 0xdf, 0xb9, 0xc8, 0x44, 0xbf, 0xb2, 0xbf, 0x14, 0x17, 0x1f, 0x81, 0x84, 0x86, 0x3e, 0x3d,
    0x61, 0x7b, 0x81, 0x5a, 0x86, 0x67, 0xbd, 0xd9, 0xfc, 0x9a, 0x31, 0x49, 0xfd, 0xe7, 0x32, 0x98,
];

pub(super) fn load(dir: &Path) -> Result<OnlineRecognizer, ChannelError> {
    // An incompatible export can abort inside the native constructor. Check every input first.
    let model_config = OnlineModelConfig {
        transducer: OnlineTransducerModelConfig {
            encoder: Some(verified(dir, "encoder.onnx", &ENCODER)?),
            decoder: Some(verified(dir, "decoder.onnx", &DECODER)?),
            joiner: Some(verified(dir, "joiner.onnx", &JOINER)?),
        },
        tokens: Some(verified(dir, "tokens.txt", &TOKENS)?),
        num_threads: 2,
        ..Default::default()
    };
    let config = OnlineRecognizerConfig {
        model_config,
        decoding_method: Some("greedy_search".into()),
        enable_endpoint: true,
        rule1_min_trailing_silence: 2.4,
        rule2_min_trailing_silence: 1.2,
        rule3_min_utterance_length: 20.0,
        ..Default::default()
    };
    OnlineRecognizer::create(&config).ok_or_else(|| "cannot open Kroko French STT".into())
}

fn verified(dir: &Path, name: &str, expected: &[u8; 32]) -> Result<String, ChannelError> {
    let path = dir
        .join(name)
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", dir.join(name).display()))?;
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
    if digest.finalize().as_slice() != expected {
        return Err(format!("expected the RoomKit Kroko French export of {name}").into());
    }
    path.into_os_string()
        .into_string()
        .map_err(|_| "sherpa-onnx needs a UTF-8 model path".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unrelated_file_is_rejected_before_native_loading() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let error = verified(dir, "Cargo.toml", &ENCODER).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("expected the RoomKit Kroko French export")
        );
    }
}
