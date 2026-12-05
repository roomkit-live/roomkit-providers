//! Select a local microphone denoiser independently of speech recognition.
use roomkit::{ChannelError, voice::pipeline::DenoiserProvider};
use std::{env, sync::Arc};

pub(super) fn selected() -> Result<Option<Arc<dyn DenoiserProvider>>, ChannelError> {
    match env::var("DENOISE").as_deref() {
        Err(env::VarError::NotPresent) | Ok("off") => Ok(None),
        Ok("dpdfnet") => Ok(Some(dpdfnet()?)),
        _ => Err("DENOISE must be off or dpdfnet".into()),
    }
}

#[cfg(feature = "sherpa-onnx")]
fn dpdfnet() -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
    use std::path::PathBuf;
    let model = if let Some(path) = env::var_os("DENOISE_MODEL") {
        PathBuf::from(path)
    } else {
        let models = env::var_os("ROOMKIT_MODELS_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
                    .map(|p| p.join("roomkit/models"))
            })
            .ok_or("set DENOISE_MODEL to dpdfnet2.onnx")?;
        models.join("dpdfnet2/dpdfnet2.onnx")
    };
    let provider = SherpaOnnxDenoiserProvider::dpdfnet2(&model).map_err(|error|
        format!("DPDFNet2 at {}: {error}. Install with python -m roomkit.local_models download dpdfnet2", model.display()))?;
    println!("RoomKit denoiser | sherpa-onnx DPDFNet2 | 16 kHz | 50 ms algorithmic delay");
    Ok(Arc::new(provider))
}

#[cfg(not(feature = "sherpa-onnx"))]
fn dpdfnet() -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    Err("build voice_channel with --features webrtc-aec,sherpa-onnx to use DENOISE=dpdfnet".into())
}
