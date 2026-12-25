//! Build an OpenAI Realtime provider for each voice session.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_openai::realtime::{OpenAIRealtimeProvider, OpenAiRealtimeConfig};
use std::sync::Arc;

pub(super) struct OpenAI;

#[derive(serde::Deserialize)]
struct Config {
    model: String,
    base_url: Option<String>,
}

impl RealtimeVendor for OpenAI {
    type Provider = OpenAIRealtimeProvider;
    const NAME: &'static str = "openai";

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid OpenAI Realtime configuration")?;
        let mut config =
            OpenAiRealtimeConfig::new(keys.remove("api_key").flatten().unwrap_or_default());
        config.model = options.model;
        if let Some(url) = options.base_url {
            config.base_url = url;
        }
        Ok(Box::new(move || {
            Ok(Arc::new(OpenAIRealtimeProvider::new(config.clone())?))
        }))
    }
}
