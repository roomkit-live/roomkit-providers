//! Local `NeuTTS` Mini speech on the shared bridge runtime.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_neutts::{NeuTtsConfig, NeuTtsProvider};
use std::sync::Arc;

pub(super) struct NeuTts;

impl TtsVendor for NeuTts {
    const NAME: &'static str = "neutts";

    fn build(config: &str, _: Keys, _: Option<&str>) -> Result<Arc<dyn TtsProvider>, String> {
        let config: NeuTtsConfig = serde_json::from_str(config).map_err(|e| e.to_string())?;
        let provider = NeuTtsProvider::new(config).map_err(|e| e.to_string())?;
        Ok(Arc::new(provider))
    }
}
