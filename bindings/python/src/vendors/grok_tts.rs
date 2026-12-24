//! Grok speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_grok::{GrokTTSConfig, GrokTTSProvider};
use std::sync::Arc;

pub(super) struct Grok;
impl TtsVendor for Grok {
    const NAME: &'static str = "grok";
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: GrokTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid Grok speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Arc::new(
            GrokTTSProvider::new(options).map_err(|e| e.to_string())?,
        ))
    }
}
