//! Fish Audio speech synthesis over the shared pull-based binding.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_fish_audio::{FishAudioTTSConfig, FishAudioTTSProvider};
use std::sync::Arc;

pub(super) struct FishAudio;
impl TtsVendor for FishAudio {
    const NAME: &'static str = "fish_audio";
    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut options: FishAudioTTSConfig =
            serde_json::from_str(config).map_err(|_| "invalid FishAudio speech configuration")?;
        options.api_key = keys.remove("api_key").flatten().unwrap_or_default();
        Ok(Arc::new(
            FishAudioTTSProvider::new(options).map_err(|e| e.to_string())?,
        ))
    }
}
