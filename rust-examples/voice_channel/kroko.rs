use roomkit::{ChannelError, voice::SttProvider};
use std::sync::Arc;

#[cfg(feature = "sherpa-onnx")]
pub(super) fn open() -> Result<Arc<dyn SttProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxSttProvider;
    use std::{env, path::PathBuf};
    if let Ok(lang) = env::var("STT_LANGUAGE")
        && !lang
            .trim()
            .split(['-', '_'])
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case("fr"))
    {
        return Err("the installed Kroko model recognizes French only; set STT_LANGUAGE=fr".into());
    }
    let model = if let Some(path) = env::var_os("SHERPA_STT_MODEL_DIR") {
        PathBuf::from(path)
    } else {
        super::model_cache()?.join(
            "zipformer-fr-kroko-2025-08-06/sherpa-onnx-streaming-zipformer-fr-kroko-2025-08-06",
        )
    };
    let provider = SherpaOnnxSttProvider::kroko_fr(&model).map_err(|error|
        format!("Kroko at {}: {error}. Install with python -m roomkit.local_models download zipformer-fr-kroko-2025-08-06", model.display()))?;
    println!("Sherpa-ONNX STT | Kroko French | local CPU | 16 kHz");
    Ok(Arc::new(provider))
}

#[cfg(not(feature = "sherpa-onnx"))]
pub(super) fn open() -> Result<Arc<dyn SttProvider>, ChannelError> {
    Err("build voice_channel with --features webrtc-aec,sherpa-onnx to use STT_PROVIDER=sherpa-onnx".into())
}
