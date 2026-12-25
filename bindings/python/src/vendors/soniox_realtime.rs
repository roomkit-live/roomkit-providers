//! Build an independent Soniox Realtime provider for each caller.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_soniox::{SonioxOmnioConfig, SonioxOmnioProvider};
use std::sync::Arc;

pub(super) struct Soniox;

#[derive(serde::Deserialize)]
struct Config {
    model: String,
    base_url: String,
    voice: String,
}

impl RealtimeVendor for Soniox {
    type Provider = SonioxOmnioProvider;
    const NAME: &'static str = "soniox";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid Soniox realtime configuration")?;
        let mut config =
            SonioxOmnioConfig::new(keys.remove("api_key").flatten().unwrap_or_default());
        config.model = options.model;
        config.base_url = options.base_url;
        config.voice = options.voice;
        Ok(Box::new(move || {
            Ok(Arc::new(SonioxOmnioProvider::new(config.clone())?))
        }))
    }
}
