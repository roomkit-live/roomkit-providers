//! Chat Completions through Vercel AI Gateway.

use std::net::SocketAddr;
use std::sync::Arc;

use roomkit_ai::ProviderError;
use roomkit_providers_openai::{ReplayWaits, TokenSource, VercelConfig};

use crate::vendor::Vendor;

#[derive(Debug)]
pub(crate) struct Vercel;

impl Vendor for Vercel {
    type Config = VercelConfig;
    type Provider = roomkit_providers_openai::Vercel;

    const NAME: &'static str = "vercel";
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
