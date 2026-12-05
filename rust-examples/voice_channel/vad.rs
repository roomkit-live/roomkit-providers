//! Choose where the voice channel detects the caller's speech boundaries.
use roomkit::{
    ChannelError,
    voice::pipeline::{EnergyVadProvider, EnergyVadProviderOptions, VadProvider},
};
use std::{env, sync::Arc};

pub(super) fn selected() -> Result<Option<Arc<dyn VadProvider>>, ChannelError> {
    match env::var("VOICE_VAD").as_deref() {
        Ok("provider") | Err(env::VarError::NotPresent) => Ok(None),
        Ok("energy") => {
            let options = EnergyVadProviderOptions::default();
            println!(
                "RoomKit VAD | local energy | {} ms of silence to end a turn",
                options.silence_threshold_ms
            );
            Ok(Some(Arc::new(EnergyVadProvider::new(options))))
        }
        Ok("ten") => Ok(Some(ten()?)),
        _ => Err("VOICE_VAD must be provider, energy or ten".into()),
    }
}

#[cfg(feature = "sherpa-onnx")]
fn ten() -> Result<Arc<dyn VadProvider>, ChannelError> {
    use roomkit_providers_sherpa_onnx::{SherpaOnnxVadConfig, SherpaOnnxVadProvider};
    let model = super::model_cache()?.join("ten-vad/ten-vad.onnx");
    let config = SherpaOnnxVadConfig::default();
    let silence = config.silence_threshold_ms;
    let vad = SherpaOnnxVadProvider::new(&model, config).map_err(|e| {
        format!(
            "TEN-VAD at {}: {e}. Install with python -m roomkit.local_models download ten-vad",
            model.display()
        )
    })?;
    println!("RoomKit VAD | sherpa-onnx TEN-VAD | 16 kHz | {silence} ms of silence to end a turn");
    Ok(Arc::new(vad))
}
#[cfg(not(feature = "sherpa-onnx"))]
fn ten() -> Result<Arc<dyn VadProvider>, ChannelError> {
    Err("build voice_channel with --features sherpa-onnx to use TEN-VAD".into())
}
