//! Build hosted recognition on the shared speech bridge.
use crate::stt::{Builder, SttVendor};
use roomkit::voice::SttProvider;
use roomkit_providers_meta::{MetaSttConfig, MetaSttProvider};
use std::sync::Arc;

pub(super) struct Meta;

impl SttVendor for Meta {
    const NAME: &'static str = "meta";
    const LABEL: &'static str = "MetaSTT";
    const BUILD: Option<Builder> = Some(build);
}

fn build(config: &str, key: Option<String>) -> Result<Arc<dyn SttProvider>, String> {
    let mut settings: MetaSttConfig =
        serde_json::from_str(config).map_err(|_| "invalid Meta STT configuration")?;
    settings.api_key = key.unwrap_or_default();
    Ok(Arc::new(
        MetaSttProvider::new(settings).map_err(|e| e.to_string())?,
    ))
}
