//! Choose where the voice channel detects the caller's speech boundaries.
use roomkit::{
    ChannelError,
    voice::pipeline::{EnergyVadProvider, EnergyVadProviderOptions, VadProvider},
};
use std::{env, sync::Arc};

pub(super) fn selected() -> Result<Option<Arc<dyn VadProvider>>, ChannelError> {
    let needs_local = env::var("STT_PROVIDER").as_deref() == Ok("llamacpp");
    let selected = match env::var("VOICE_VAD") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) if needs_local => "energy".into(),
        Err(env::VarError::NotPresent) => "provider".into(),
        Err(e) => return Err(e.into()),
    };
    match selected.as_str() {
        "provider" if needs_local => {
            Err("llama.cpp STT needs VOICE_VAD=energy or ten to end an utterance".into())
        }
        "provider" => Ok(None),
        "energy" => {
            let options = EnergyVadProviderOptions::default();
            println!(
                "RoomKit VAD | local energy | {} ms of silence to end a turn",
                options.silence_threshold_ms
            );
            Ok(Some(Arc::new(EnergyVadProvider::new(options))))
        }
        "ten" => Ok(Some(ten()?)),
        _ => Err("VOICE_VAD must be provider, energy or ten".into()),
    }
}

#[cfg(feature = "sherpa-onnx")]
pub(super) fn ten() -> Result<Arc<dyn VadProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::{SherpaOnnxVadConfig, SherpaOnnxVadProvider};
    let model = super::model_cache()?.join("ten-vad/ten-vad.onnx");
    let mut config = SherpaOnnxVadConfig::default();
    if let Some(value) = env::var_os("TEN_VAD_THRESHOLD") {
        config.threshold = value
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or("TEN_VAD_THRESHOLD must be a speech probability, for example 0.5")?;
    }
    if !model.try_exists()? {
        return Err(format!("missing TEN-VAD model at {}. Install with python -m roomkit.local_models download ten-vad", model.display()).into());
    }
    let (threshold, silence) = (config.threshold, config.silence_threshold_ms);
    let vad = SherpaOnnxVadProvider::new(&model, config)?;
    println!(
        "RoomKit VAD | sherpa-onnx TEN-VAD | 16 kHz | threshold {threshold} | {silence} ms of silence to end a turn"
    );
    Ok(Arc::new(vad))
}
#[cfg(not(feature = "sherpa-onnx"))]
pub(super) fn ten() -> Result<Arc<dyn VadProvider>, ChannelError> {
    Err("build voice_channel with --features sherpa-onnx to use TEN-VAD".into())
}
