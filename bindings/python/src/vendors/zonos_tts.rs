//! Speech from a user-managed ZONOS3 v2 server.
use crate::{sms_vendor::Keys, tts::TtsVendor};
use roomkit::voice::TtsProvider;
use roomkit_providers_zonos::{ZonosTtsConfig, ZonosTtsProvider};
use std::sync::Arc;

pub(super) struct Zonos;

impl TtsVendor for Zonos {
    const NAME: &'static str = "zonos";

    fn build(
        config: &str,
        mut keys: Keys,
        _: Option<&str>,
    ) -> Result<Arc<dyn TtsProvider>, String> {
        let mut config: ZonosTtsConfig =
            serde_json::from_str(config).map_err(|_| "invalid ZONOS3 configuration")?;
        config.access_token = keys.remove("access_token").flatten();
        config.session_id = keys.remove("session_id").flatten();
        let provider = ZonosTtsProvider::new(config).map_err(|e| e.to_string())?;
        Ok(Arc::new(provider))
    }
}
