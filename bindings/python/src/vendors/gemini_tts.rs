//! Gemini speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_gemini::{GeminiTTSConfig, GeminiTTSProvider};
use std::sync::Arc;

pub(super) struct Gemini;
impl TtsVendor for Gemini {
    const NAME: &'static str = "gemini";
    fn presets() -> Vec<roomkit::voice::VoiceInfo> {
        GeminiTTSProvider::available_voices()
    }
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: GeminiTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid Gemini speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Arc::new(
            GeminiTTSProvider::new(options).map_err(|e| e.to_string())?,
        ))
    }
}
