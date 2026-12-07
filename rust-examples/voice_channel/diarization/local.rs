//! Pair a plain recognizer with the local diarization stage in the ordinary voice channel.
use roomkit::{ChannelError, VoiceChannelOptions};

#[cfg(all(feature = "nemotron", feature = "sherpa-onnx"))]
pub(super) fn options() -> Result<VoiceChannelOptions, ChannelError> {
    use crate::{model_cache, sherpa, vad};
    use roomkit::voice::pipeline::AudioPipelineConfig;
    use roomkit_providers_nemotron::NemotronDiarizationProvider;
    use std::{env, path::PathBuf, sync::Arc};
    let path = match env::var_os("NEMOTRON_DIAR_MODEL") {
        Some(path) => PathBuf::from(path),
        None => model_cache()?.join("nemotron-3-diarization/nemotron3_diar_v3.onnx"),
    };
    let stage = NemotronDiarizationProvider::new(&path)
        .map_err(|e| format!("load Nemotron diarization from {}: {e}", path.display()))?;
    println!("RoomKit diarization | Nemotron 3 | local CPU | 640 ms input buffer");
    let vad = match env::var_os("VOICE_VAD") {
        None => vad::ten()?,
        Some(_) => {
            vad::selected()?.ok_or("local diarization demo requires VOICE_VAD=ten or energy")?
        }
    };
    Ok(VoiceChannelOptions {
        stt: Some(sherpa::open()?),
        pipeline: Some(AudioPipelineConfig {
            vad: Some(vad),
            diarization: Some(Arc::new(stage)),
            ..Default::default()
        }),
        pipeline_speakers: true,
        ..Default::default()
    })
}

#[cfg(not(all(feature = "nemotron", feature = "sherpa-onnx")))]
pub(super) fn options() -> Result<VoiceChannelOptions, ChannelError> {
    Err(
        "build voice_channel with the nemotron and sherpa-onnx features for local diarization"
            .into(),
    )
}
