//! Azure Speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_azure::{AzureSpeechTTSConfig, AzureSpeechTTSProvider};
use std::sync::Arc;

pub(super) struct AzureSpeech;
impl TtsVendor for AzureSpeech {
    const NAME: &'static str = "azure_speech";
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: AzureSpeechTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid AzureSpeech speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Arc::new(
            AzureSpeechTTSProvider::new(options).map_err(|e| e.to_string())?,
        ))
    }
}
