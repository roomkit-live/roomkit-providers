//! Chat Completions through Amazon Bedrock Runtime.

use std::net::SocketAddr;
use std::sync::Arc;

use roomkit_ai::ProviderError;
use roomkit_providers_openai::{BedrockConfig, ReplayWaits, TokenSource};

use crate::vendor::Vendor;

#[derive(Debug)]
pub(crate) struct Bedrock;

impl Vendor for Bedrock {
    type Config = BedrockConfig;
    type Provider = roomkit_providers_openai::Bedrock;

    const NAME: &'static str = "bedrock";
    const RECORDED_AS: &'static str = Self::NAME;
    const LABEL: &'static str = Self::NAME;

    fn label(provider: &Self::Provider) -> &str {
        provider.label()
    }

    fn keyed(mut config: Self::Config, key: Option<String>) -> Self::Config {
        config.chat.api_key = key.unwrap_or_default();
        config
    }

    fn token_sourced(
        mut config: Self::Config,
        source: Arc<dyn TokenSource>,
    ) -> Option<Self::Config> {
        config.chat.token_source = Some(source);
        Some(config)
    }

    fn built(config: Self::Config) -> Result<Self::Provider, ProviderError> {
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
