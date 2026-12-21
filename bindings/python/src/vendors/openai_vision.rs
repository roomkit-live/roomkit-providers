//! Single-frame vision requests.
use crate::{
    errors::Failure,
    remote_vision::{Backend, Host, RemoteVisionVendor},
};
use roomkit_providers_openai::{OpenAiVision as Native, OpenAiVisionConfig};
use std::sync::Arc;

pub(super) struct OpenAiVision;

impl RemoteVisionVendor for OpenAiVision {
    type Config = OpenAiVisionConfig;
    const NAME: &'static str = "openai";
    fn provider(mut config: Self::Config, key: String, host: Host) -> Result<Backend, Failure> {
        config.api_key = key;
        let provider = match host {
            Some(host) => Native::with_transport(config, host)?,
            None => Native::new(config)?,
        };
        Ok(Arc::new(provider))
    }
}
