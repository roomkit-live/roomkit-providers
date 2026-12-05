//! Select a local streaming transducer without changing the voice channel.
use roomkit::{ChannelError, voice::SttProvider};
use std::sync::Arc;

#[cfg(feature = "sherpa-onnx")]
use {
    roomkit_providers_sherpa_onnx::{SherpaOnnxSttConfig, SherpaOnnxSttProvider},
    std::{
        env,
        path::{Path, PathBuf},
    },
};

#[cfg(feature = "sherpa-onnx")]
pub(super) fn open() -> Result<Arc<dyn SttProvider>, ChannelError> {
    let selected = env::var("SHERPA_STT_MODEL").unwrap_or_else(|_| "kroko-fr".into());
    let dir = env::var_os("SHERPA_STT_MODEL_DIR").map(PathBuf::from);
    let (mut config, directory) = match selected.as_str() {
        "kroko-fr" => (
            SherpaOnnxSttConfig::kroko_fr()?,
            catalog_dir(
                dir,
                "zipformer-fr-kroko-2025-08-06",
                "sherpa-onnx-streaming-zipformer-fr-kroko-2025-08-06",
            )?,
        ),
        "nemotron" => (
            SherpaOnnxSttConfig::from_json(include_str!("models/nemotron.json"))?,
            catalog_dir(
                dir,
                "nemotron-3.5-asr-streaming-0.6b-560ms-int8",
                "sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11",
            )?,
        ),
        file => {
            let path = Path::new(file);
            let data = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot open SHERPA_STT_MODEL {file}: {e}"))?;
            let directory =
                dir.unwrap_or_else(|| path.parent().unwrap_or(Path::new(".")).to_owned());
            (SherpaOnnxSttConfig::from_json(&data)?, directory)
        }
    };
    if let Ok(language) = env::var("STT_LANGUAGE") {
        config.set_language(&language)?;
    }
    let label = format!(
        "{} | language {} | local CPU | 16 kHz",
        config.name(),
        config.language()
    );
    let provider = SherpaOnnxSttProvider::new(config, directory)?;
    println!("Sherpa-ONNX STT | {label}");
    Ok(Arc::new(provider))
}

#[cfg(feature = "sherpa-onnx")]
fn catalog_dir(
    directory: Option<PathBuf>,
    id: &str,
    export: &str,
) -> Result<PathBuf, ChannelError> {
    if let Some(path) = directory {
        return Ok(path);
    }
    let path = super::model_cache()?.join(id).join(export);
    if !path.is_dir() {
        return Err(format!(
            "missing model at {}: install with python -m roomkit.local_models download {id}",
            path.display()
        )
        .into());
    }
    Ok(path)
}

#[cfg(not(feature = "sherpa-onnx"))]
pub(super) fn open() -> Result<Arc<dyn SttProvider>, ChannelError> {
    Err("build voice_channel with --features webrtc-aec,sherpa-onnx to use STT_PROVIDER=sherpa-onnx".into())
}

pub(super) async fn check_model() -> Result<(), ChannelError> {
    use roomkit::voice::{AudioChunk, SttAudio};
    let provider = open()?;
    let silence = AudioChunk::new(vec![0; 64_000].into());
    provider.transcribe(SttAudio::Chunk(silence), None).await?;
    provider.close().await?;
    println!("Local STT model loaded and decoded audio.");
    Ok(())
}

#[cfg(all(test, feature = "sherpa-onnx"))]
mod tests {
    use super::*;

    #[test]
    fn the_nemotron_preset_preserves_regional_prompts_and_rejects_unsupported_ones() {
        let mut config =
            SherpaOnnxSttConfig::from_json(include_str!("models/nemotron.json")).unwrap();
        for (tag, expected) in [
            ("fr_CA", "fr-CA"),
            ("fr", "fr"),
            ("en", "en"),
            ("auto", "auto"),
        ] {
            config.set_language(tag).unwrap();
            assert_eq!(config.language(), expected);
        }
        assert!(config.set_language("en-CA").is_err());
        assert!(config.set_language("zzz").is_err());
    }
}
