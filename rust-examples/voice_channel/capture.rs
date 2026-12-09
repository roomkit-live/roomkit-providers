//! Configure microphone gain, denoising and optional WAV captures for the example.
use roomkit::{
    ChannelError,
    voice::pipeline::{AgcConfig, AudioPipelineConfig, PipelineDebugTaps},
};
use std::{
    env,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn configure(
    pipeline: &mut AudioPipelineConfig,
    native_aec: bool,
    playback: bool,
) -> Result<(), ChannelError> {
    match env::var("VOICE_AGC").as_deref() {
        Ok("simple") => {
            let config = AgcConfig::default();
            println!(
                "RoomKit AGC | simple | target {} dBFS | maximum gain {} dB",
                config.target_level_dbfs, config.max_gain_db
            );
            pipeline.agc_config = Some(config);
        }
        #[cfg(feature = "webrtc-agc")]
        Ok("webrtc") => {
            pipeline.agc = Some(std::sync::Arc::new(
                roomkit_providers_local_audio::WebRtcAgcProvider::default(),
            ));
            println!("RoomKit AGC | WebRTC AGC2 | adaptive digital gain");
        }
        #[cfg(not(feature = "webrtc-agc"))]
        Ok("webrtc") => return Err("enable the webrtc-agc feature for VOICE_AGC=webrtc".into()),
        Err(env::VarError::NotPresent) | Ok("off") => {}
        _ => return Err("VOICE_AGC must be off, simple or webrtc".into()),
    }
    pipeline.denoiser = super::denoise::selected()?;
    pipeline.debug_taps = selected(pipeline, native_aec, playback)?;
    if pipeline.debug_taps.is_some() && pipeline.denoiser.is_none() {
        println!("RoomKit denoiser | off | 04_post_denoiser contains the input to this stage");
    }
    Ok(())
}

fn selected(
    pipeline: &AudioPipelineConfig,
    native_aec: bool,
    playback: bool,
) -> Result<Option<PipelineDebugTaps>, ChannelError> {
    let Some(dir) = take_directory()? else {
        return Ok(None);
    };
    let with_gain = pipeline.agc.is_some() || pipeline.agc_config.is_some();
    let mut stages = vec!["raw".into()];
    if native_aec {
        stages.extend(["transport_raw".into(), "aec_reference".into()]);
    }
    if with_gain {
        stages.push("post_agc".into());
    }
    stages.push("post_denoiser".into());
    let segments = if pipeline.vad.is_some() {
        stages.push("post_vad_speech".into());
        ", 05_post_vad_speech_NNN"
    } else {
        ""
    };
    let outbound = if playback {
        stages.extend(["outbound_raw".into(), "outbound_final".into()]);
        ", 06_outbound_raw, 07_outbound_final"
    } else {
        ""
    };
    let transport = if native_aec { "00_transport_raw, " } else { "" };
    let reference = if native_aec { ", 08_aec_reference" } else { "" };
    let gain = if with_gain { ", 03_post_agc" } else { "" };
    println!(
        "Audio WAVs | {} | {transport}01_raw{gain}, 04_post_denoiser{segments}{outbound}{reference}",
        dir.display()
    );
    Ok(Some(PipelineDebugTaps {
        output_dir: dir
            .into_os_string()
            .into_string()
            .map_err(|_| "DEBUG_TAPS_DIR must be UTF-8")?,
        stages,
        ..Default::default()
    }))
}

pub(super) fn take_directory() -> Result<Option<PathBuf>, ChannelError> {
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
    Ok(Some(dir))
}

#[cfg(all(test, feature = "sherpa-onnx"))]
#[path = "capture_tests.rs"]
mod tests;
