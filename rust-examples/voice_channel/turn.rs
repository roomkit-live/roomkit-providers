//! Optional semantic endpoint after local speech segmentation.
use roomkit::{ChannelError, voice::pipeline::TurnDetector};
use std::{env, sync::Arc};

pub(super) fn selected(local_vad: bool) -> Result<Option<Arc<dyn TurnDetector>>, ChannelError> {
    match env::var("VOICE_TURN_DETECTOR").as_deref() {
        Err(env::VarError::NotPresent) | Ok("off") => Ok(None),
        Ok("smart-turn") if local_vad => Ok(Some(open()?)),
        Ok("smart-turn") => {
            Err("select VOICE_VAD=ten or energy to give Smart Turn microphone audio".into())
        }
        _ => Err("VOICE_TURN_DETECTOR must be off or smart-turn".into()),
    }
}
#[cfg(feature = "smart-turn")]
fn open() -> Result<Arc<dyn TurnDetector>, ChannelError> {
    use roomkit_providers_smart_turn::{SmartTurnConfig, SmartTurnDetector};
    let model = super::model_cache()?.join("smart-turn-v3.2-cpu/smart-turn-v3.2-cpu.onnx");
    if !model.is_file() {
        return Err(
            "install the model with python -m roomkit.local_models download smart-turn-v3.2-cpu"
                .into(),
        );
    }
    let mut config = SmartTurnConfig::new(model);
    if let Ok(threshold) = env::var("SMART_TURN_THRESHOLD") {
        config.threshold = threshold.parse()?;
    }
    println!(
        "RoomKit turn detector | Smart Turn v3.2 | local CPU | threshold {}",
        config.threshold
    );
    Ok(Arc::new(SmartTurnDetector::new(config)?))
}
#[cfg(not(feature = "smart-turn"))]
fn open() -> Result<Arc<dyn TurnDetector>, ChannelError> {
    Err("build voice_channel with the smart-turn feature".into())
}
