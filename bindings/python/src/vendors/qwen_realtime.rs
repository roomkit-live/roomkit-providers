//! Build a duplex `QwenCloud` session with hosted reasoning.
use crate::{
    realtime::{Factory, RealtimeVendor},
    sms_vendor::Keys,
};
use roomkit_providers_openai::live::{QwenLiveConfig, QwenLiveProvider};
use std::{sync::Arc, time::Duration};

pub(super) struct QwenLive;

#[derive(serde::Deserialize)]
struct Config {
    region: String,
    base_url: Option<String>,
    model: String,
    backend_model: Option<String>,
    backend_instructions: Option<String>,
    delegation_policy: Option<String>,
    frontend_tools: bool,
    idle_timeout_s: Option<u32>,
    wake_threshold: f64,
    turn_gap_s: f64,
}

impl RealtimeVendor for QwenLive {
    type Provider = QwenLiveProvider;
    const NAME: &'static str = "qwen_live";
    const RAW_EVENTS: bool = true;

    fn configure(json: &str, mut keys: Keys) -> Result<Factory<Self::Provider>, String> {
        let options: Config =
            serde_json::from_str(json).map_err(|_| "invalid Qwen Live configuration")?;
        let mut config = QwenLiveConfig::new(keys.remove("api_key").flatten().unwrap_or_default());
        config.region = options.region;
        config.base_url = options.base_url;
        config.model = options.model;
        config.backend_model = options.backend_model;
        config.backend_instructions = options.backend_instructions;
        config.delegation_policy = options.delegation_policy;
        config.frontend_tools = options.frontend_tools;
        config.idle_timeout_s = options.idle_timeout_s;
        config.wake_threshold = options.wake_threshold;
        config.turn_gap = Duration::try_from_secs_f64(options.turn_gap_s)
            .map_err(|_| "invalid Qwen Live turn gap")?;
        Ok(Box::new(move || {
            Ok(Arc::new(Self::Provider::new(config.clone())?))
        }))
    }
}
