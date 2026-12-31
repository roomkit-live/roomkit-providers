//! Qwen Audio synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::{TtsProvider, VoiceInfo};
use roomkit_providers_qwen::{QwenAudioTTSConfig, QwenAudioTTSProvider};
use std::sync::Arc;

pub(super) struct QwenAudio;

impl TtsVendor for QwenAudio {
    const NAME: &'static str = "qwen_audio";

    fn presets() -> Vec<VoiceInfo> {
        QwenAudioTTSProvider::available_voices()
    }

    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: QwenAudioTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid Qwen Audio speech settings")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        let provider = QwenAudioTTSProvider::new(options).map_err(|e| e.to_string())?;
        Ok(Arc::new(provider))
    }
}
