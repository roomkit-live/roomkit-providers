//! Capture one microphone take on both sides of the denoiser.
use roomkit::{ChannelError, voice::pipeline::PipelineDebugTaps};
use std::{
    env,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn selected() -> Result<Option<PipelineDebugTaps>, ChannelError> {
    let Some(base) = env::var_os("DEBUG_TAPS_DIR").filter(|dir| !dir.is_empty()) else {
        return Ok(None);
    };
    let base = PathBuf::from(base);
    if base
        .components()
        .any(|component| component == std::path::Component::ParentDir)
    {
        return Err("DEBUG_TAPS_DIR must not contain '..'".into());
    }
    std::fs::create_dir_all(&base)
        .map_err(|e| format!("DEBUG_TAPS_DIR {}: {e}", base.display()))?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = base.join(format!("take-{stamp}-{}", std::process::id()));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&dir)
        .map_err(|e| format!("creating microphone take {}: {e}", dir.display()))?;
    // Keep diagnostic write failures visible even without the latency profiler.
    let _subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .try_init();
    println!(
        "Microphone WAVs | {} | 01_raw before denoising, 04_post_denoiser after",
        dir.display()
    );
    Ok(Some(PipelineDebugTaps {
        output_dir: dir
            .into_os_string()
            .into_string()
            .map_err(|_| "DEBUG_TAPS_DIR must be UTF-8")?,
        stages: vec!["raw".into(), "post_denoiser".into()],
        ..Default::default()
    }))
}

#[cfg(all(test, feature = "sherpa-onnx"))]
#[path = "capture_tests.rs"]
mod tests;
