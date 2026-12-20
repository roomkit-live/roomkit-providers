//! Local Glimmer chat.
use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_openai::{MuseInferenceConfig, ReplayWaits};

use crate::vendor::Vendor;

/// A Muse Inference server's Chat Completions.
#[derive(Debug)]
pub(crate) struct MuseInference;

impl Vendor for MuseInference {
    type Config = MuseInferenceConfig;
    type Provider = roomkit_providers_openai::MuseInference;

    const NAME: &'static str = "muse_inference";
    const RECORDED_AS: &'static str = "muse_inference";
    const LABEL: &'static str = "muse_inference";

    fn label(provider: &Self::Provider) -> &str {
        provider.label()
    }

    fn keyed(config: MuseInferenceConfig, _: Option<String>) -> MuseInferenceConfig {
        config
    }

    fn built(config: MuseInferenceConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
        clock: f64,
    ) -> Result<(Self::Provider, ReplayWaits), ProviderError> {
        provider.replaying(fake, clock)
    }
}
