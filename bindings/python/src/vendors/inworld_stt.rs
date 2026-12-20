//! Inworld speech recognition over the shared STT bridge.
use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_inworld::{InworldSTTConfig, InworldSTTProvider};
use std::sync::Arc;

pub(super) struct Inworld;

impl SttVendor for Inworld {
    const NAME: &'static str = "inworld";
    const LABEL: &'static str = "InworldSTT";
    const BUILD: Option<Builder> = Some(build);
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let mut options: InworldSTTConfig =
        serde_json::from_str(config).map_err(|_| "invalid Inworld settings")?;
    options.api_key = key.unwrap_or_default();
    Ok(Arc::new(
        InworldSTTProvider::new(options).map_err(|e| e.to_string())?,
    ))
}
