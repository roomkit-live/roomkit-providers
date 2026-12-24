//! Voxtral speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_mistral::{VoxtralTTSConfig, VoxtralTTSProvider};
use std::sync::Arc;

pub(super) struct Voxtral;
impl TtsVendor for Voxtral {
    const NAME: &'static str = "voxtral";
    fn presets() -> Vec<roomkit::voice::VoiceInfo> {
        VoxtralTTSProvider::available_voices()
    }
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: VoxtralTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid Voxtral speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Arc::new(
            VoxtralTTSProvider::new(options).map_err(|e| e.to_string())?,
        ))
    }
}
