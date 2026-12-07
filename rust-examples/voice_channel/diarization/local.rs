//! Pair a plain recognizer with the local diarization stage in the ordinary voice channel.
use roomkit::{ChannelError, VoiceChannelOptions};

#[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
pub(super) fn options(profile: bool) -> Result<VoiceChannelOptions, ChannelError> {
    use crate::{model_cache, sherpa};
    use roomkit::voice::pipeline::AudioPipelineConfig;
    use roomkit_providers_nemotron::NemotronDiarizationProvider;
    use std::{env, path::PathBuf, sync::Arc};
    trace_activity(profile)?;
    let path = match env::var_os("NEMOTRON_DIAR_MODEL") {
        Some(path) => PathBuf::from(path),
        None => model_cache()?.join("nemotron-3-diarization/nemotron3_diar_v3.onnx"),
    };
    let stage = NemotronDiarizationProvider::new(&path)
        .map_err(|e| format!("load Nemotron diarization from {}: {e}", path.display()))?;
    println!("RoomKit diarization | Nemotron 3 | local CPU | 640 ms input buffer");
    Ok(VoiceChannelOptions {
        stt: Some(sherpa::open()?),
        pipeline: Some(AudioPipelineConfig {
            vad: Some(selected_vad()?),
            diarization: Some(Arc::new(stage)),
            debug_taps: crate::capture::selected()?,
            ..Default::default()
        }),
        pipeline_speakers: true,
        ..Default::default()
    })
}

#[cfg(not(all(feature = "nemotron", feature = "sherpa-onnx")))]
pub(super) fn options(_: bool) -> Result<VoiceChannelOptions, ChannelError> {
    Err(
        "build voice_channel with the nemotron and sherpa-onnx features for local diarization"
            .into(),
    )
}

#[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
fn trace_activity(profile: bool) -> Result<(), ChannelError> {
    use tracing_subscriber::{filter::Targets, fmt::writer::MakeWriterExt, prelude::*};
    const OVERLAP: &str = "roomkit_providers_nemotron::overlap";
    let mut targets = Targets::new()
        .with_default(tracing::Level::WARN)
        .with_target(OVERLAP, tracing::Level::DEBUG)
        .with_target("roomkit::voice::pipeline::debug_taps", tracing::Level::WARN);
    if profile {
        targets = targets.with_target(
            "roomkit_providers_nemotron::activity",
            tracing::Level::DEBUG,
        );
    }
    tracing_subscriber::registry()
        .with(targets)
        .with(
            tracing_subscriber::fmt::layer()
                .without_time()
                .with_level(false)
                .with_target(false)
                .with_ansi(false)
                .with_writer(
                    super::display::transcript_writer
                        .with_filter(|event| {
                            event.target() == OVERLAP && *event.level() == tracing::Level::DEBUG
                        })
                        .or_else(std::io::stderr),
                ),
        )
        .try_init()?;
    Ok(())
}

#[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
fn selected_vad() -> Result<std::sync::Arc<dyn roomkit::voice::pipeline::VadProvider>, ChannelError>
{
    match std::env::var_os("VOICE_VAD") {
        None => crate::vad::ten(),
        Some(_) => crate::vad::selected()?
            .ok_or_else(|| "local diarization demo requires VOICE_VAD=ten or energy".into()),
    }
}
#[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
pub(super) fn multitalker(profile: bool) -> Result<VoiceChannelOptions, ChannelError> {
    trace_activity(profile)?;
    let stt = super::multitalker::provider()?;
    println!("Parakeet Multitalker TDT | local CPU | per-speaker transcript");
    Ok(VoiceChannelOptions {
        stt: Some(std::sync::Arc::new(stt)),
        pipeline: Some(roomkit::voice::pipeline::AudioPipelineConfig {
            vad: Some(selected_vad()?),
            debug_taps: crate::capture::selected()?,
            ..Default::default()
        }),
        ..Default::default()
    })
}
