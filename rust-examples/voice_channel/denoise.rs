//! Select a local microphone denoiser independently of speech recognition.
use roomkit::{ChannelError, voice::pipeline::DenoiserProvider};
use std::{env, sync::Arc};

pub(super) fn selected() -> Result<Option<Arc<dyn DenoiserProvider>>, ChannelError> {
    match env::var("DENOISE").as_deref() {
        Err(env::VarError::NotPresent) | Ok("off") => Ok(None),
        Ok("voxlock") => voxlock(),
        Ok("dpdfnet") => Ok(Some(dpdfnet()?)),
        _ => Err("DENOISE must be off, dpdfnet or voxlock".into()),
    }
}

#[cfg(feature = "sherpa-onnx")]
fn voxlock() -> Result<Option<Arc<dyn DenoiserProvider>>, ChannelError> {
    match env::var("VOXLOCK_ENROLLMENT").as_deref() {
        Err(env::VarError::NotPresent) | Ok("saved") => saved_voxlock(),
        Ok("auto") => Ok(Some(open_voxlock(None)?)),
        _ => Err("VOXLOCK_ENROLLMENT must be saved or auto".into()),
    }
}

#[cfg(feature = "sherpa-onnx")]
#[expect(
    clippy::print_stderr,
    reason = "warn when the requested voice isolation is unavailable"
)]
fn saved_voxlock() -> Result<Option<Arc<dyn DenoiserProvider>>, ChannelError> {
    use std::path::PathBuf;
    let reference = env::var_os("VOXLOCK_VOICE_SAMPLE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(super::enrol::saved_path);
    let Some(reference) = reference else {
        eprintln!(
            "Warning: no home directory for the VoxLock voice. Continuing without speaker isolation. Set VOXLOCK_VOICE_SAMPLE to a reference WAV."
        );
        return Ok(None);
    };
    if !reference.try_exists()? {
        eprintln!(
            "Warning: no VoxLock voice at {}. Continuing without speaker isolation. Run voice_channel --enrol for the default voice, or point VOXLOCK_VOICE_SAMPLE to an existing WAV.",
            reference.display()
        );
        return Ok(None);
    }
    Ok(Some(open_voxlock(Some(&reference))?))
}

#[cfg(feature = "sherpa-onnx")]
fn open_voxlock(
    reference: Option<&std::path::Path>,
) -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
    use std::path::PathBuf;
    let dir = match env::var_os("VOXLOCK_MODEL_DIR") {
        Some(path) => PathBuf::from(path),
        None => roomkit_providers_local_models::default_models_dir()?.join("voxlock-1.2.0-int8"),
    };
    let provider = SherpaOnnxDenoiserProvider::voxlock(&dir, reference)?;
    let mode = reference.map_or_else(
        || "automatic | speak alone for the first 3 s of detected speech".to_owned(),
        |path| format!("reference {}", path.display()),
    );
    println!("RoomKit denoiser | sherpa-onnx VoxLock 1.2.0 INT8 | {mode}");
    Ok(Arc::new(provider))
}

#[cfg(feature = "sherpa-onnx")]
fn dpdfnet() -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    use roomkit_providers_local_models::local_model_config;
    use roomkit_providers_sherpa_onnx::SherpaOnnxDenoiserProvider;
    use std::path::PathBuf;
    let model = if let Some(path) = env::var_os("DENOISE_MODEL") {
        PathBuf::from(path)
    } else {
        local_model_config("dpdfnet2", "sherpa-onnx-denoiser", None)?
            .path("model")?
            .to_owned()
    };
    let provider = SherpaOnnxDenoiserProvider::dpdfnet2(&model)
        .map_err(|error| format!("DPDFNet2 at {}: {error}", model.display()))?;
    println!("RoomKit denoiser | sherpa-onnx DPDFNet2 | 16 kHz | 50 ms algorithmic delay");
    Ok(Arc::new(provider))
}

#[cfg(not(feature = "sherpa-onnx"))]
fn dpdfnet() -> Result<Arc<dyn DenoiserProvider>, ChannelError> {
    Err("build voice_channel with --features webrtc-aec,sherpa-onnx to use a local denoiser".into())
}

#[cfg(not(feature = "sherpa-onnx"))]
fn voxlock() -> Result<Option<Arc<dyn DenoiserProvider>>, ChannelError> {
    Err("build voice_channel with --features webrtc-aec,sherpa-onnx to use VoxLock".into())
}
