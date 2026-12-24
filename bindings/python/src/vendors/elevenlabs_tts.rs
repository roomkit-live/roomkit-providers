//! ElevenLabs speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_elevenlabs::{ElevenLabsConfig, ElevenLabsTtsProvider};
use std::sync::Arc;

pub(super) struct ElevenLabs;
impl TtsVendor for ElevenLabs {
    const NAME: &'static str = "elevenlabs";
    fn presets() -> Vec<roomkit::voice::VoiceInfo> {
        ElevenLabsTtsProvider::available_voices()
    }
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: ElevenLabsConfig =
            serde_json::from_str(config).map_err(|_| "invalid ElevenLabs speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        let provider = ElevenLabsTtsProvider::new(options).map_err(|e| e.to_string())?;
        #[cfg(feature = "testing")]
        let provider = crate::tts_peer::direct(provider, config, ElevenLabsTtsProvider::point_at)?;
        Ok(Arc::new(provider))
    }
}
