//! Single-frame vision requests.
use crate::{
    errors::Failure,
    remote_vision::{Backend, Host, RemoteVisionVendor},
};
use roomkit_providers_gemini::{GeminiVision as Native, GeminiVisionConfig};
use std::sync::Arc;

pub(super) struct GeminiVision;

impl RemoteVisionVendor for GeminiVision {
    type Config = GeminiVisionConfig;
    const NAME: &'static str = "gemini";
    fn provider(mut config: Self::Config, key: String, host: Host) -> Result<Backend, Failure> {
        config.api_key = key;
        let provider = match host {
            Some(host) => Native::with_transport(config, host)?,
            None => Native::new(config)?,
        };
        Ok(Arc::new(provider))
    }
}
