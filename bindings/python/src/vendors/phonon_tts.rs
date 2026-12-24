//! Local CPU synthesis. All configuration and inference live in the provider crate.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_phonon::{PhononTtsConfig, PhononTtsProvider};
use std::sync::Arc;

pub(super) struct Phonon;

impl TtsVendor for Phonon {
    const NAME: &'static str = "phonon";

    fn build(config: &str, _: Keys, _: Option<&str>) -> Result<Arc<dyn TtsProvider>, String> {
        let config: PhononTtsConfig = serde_json::from_str(config).map_err(|e| e.to_string())?;
        let provider = PhononTtsProvider::new(config).map_err(|e| e.to_string())?;
        Ok(Arc::new(provider))
    }
}
