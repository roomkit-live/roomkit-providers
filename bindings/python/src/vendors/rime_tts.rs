//! Rime speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_rime::{RimeTTSConfig, RimeTTSProvider};
use std::sync::Arc;

pub(super) struct Rime;
impl TtsVendor for Rime {
    const NAME: &'static str = "rime";
    fn presets() -> Vec<roomkit::voice::VoiceInfo> {
        RimeTTSProvider::available_voices()
    }
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: RimeTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid Rime speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Arc::new(
            RimeTTSProvider::new(options).map_err(|e| e.to_string())?,
        ))
    }
}
