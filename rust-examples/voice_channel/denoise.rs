//! Select a local microphone denoiser independently of speech recognition.
use roomkit::{ChannelError, voice::pipeline::DenoiserProvider};
use std::{env, sync::Arc};

pub(super) fn selected() -> Result<Option<Arc<dyn DenoiserProvider>>, ChannelError> {
    match env::var("DENOISE").as_deref() {
        Err(env::VarError::NotPresent) | Ok("off") => Ok(None),
        Ok(mode @ ("dpdfnet" | "voxlock")) => Ok(Some(local(mode)?)),
        _ => Err("DENOISE must be off, dpdfnet or voxlock".into()),
    }
}

#[cfg(feature = "sherpa-onnx")]
fn local(mode: &str) -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    if mode == "voxlock" {
        return voxlock();
    }
    dpdfnet()
}

#[cfg(feature = "sherpa-onnx")]
fn voxlock() -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
    use std::path::PathBuf;
    let dir = match env::var_os("VOXLOCK_MODEL_DIR") {
        Some(path) => PathBuf::from(path),
        None => super::model_cache()?.join("voxlock-1.2.0-int8"),
    };
    let reference = env::var_os("VOXLOCK_VOICE_SAMPLE").map(PathBuf::from);
    let provider = SherpaOnnxDenoiserProvider::voxlock(&dir, reference.as_deref())?;
    let enrollment = if reference.is_some() {
        "reference WAV"
    } else {
        "automatic | speak alone for the first 3 s of detected speech"
    };
    println!("RoomKit denoiser | sherpa-onnx VoxLock 1.2.0 INT8 | 16 kHz | {enrollment}");
    Ok(Arc::new(provider))
}

#[cfg(feature = "sherpa-onnx")]
fn dpdfnet() -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
    use std::path::PathBuf;
    let model = if let Some(path) = env::var_os("DENOISE_MODEL") {
        PathBuf::from(path)
    } else {
        super::model_cache()?.join("dpdfnet2/dpdfnet2.onnx")
    };
    let provider = SherpaOnnxDenoiserProvider::dpdfnet2(&model).map_err(|error|
        format!("DPDFNet2 at {}: {error}. Install with python -m roomkit.local_models download dpdfnet2", model.display()))?;
    println!("RoomKit denoiser | sherpa-onnx DPDFNet2 | 16 kHz | 50 ms algorithmic delay");
    Ok(Arc::new(provider))
}

#[cfg(not(feature = "sherpa-onnx"))]
fn local(_mode: &str) -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    Err("build voice_channel with --features webrtc-aec,sherpa-onnx to use a local denoiser".into())
}
