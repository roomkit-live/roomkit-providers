//! `OpenAI`'s part: its configuration, how its provider is built, and the
//! names `RoomKit` knows it by.

use std::net::SocketAddr;
use std::sync::Arc;

use roomkit_ai::ProviderError;
use roomkit_providers_openai::{OpenAiConfig, ReplayWaits, TokenSource};

use crate::vendor::Vendor;

/// `OpenAI`'s Chat Completions and Responses.
#[derive(Debug)]
pub(crate) struct OpenAi;

impl Vendor for OpenAi {
    type Config = OpenAiConfig;
    type Provider = roomkit_providers_openai::OpenAi;

    const NAME: &'static str = "openai";
    const RECORDED_AS: &'static str = "OpenAIAIProvider";
    const LABEL: &'static str = "openai";

    // The configuration always states a key, an empty one for a server
    // that asks for none: with none stated, nothing is sent in its place.
    fn label(provider: &Self::Provider) -> &str {
        provider.label()
    }

    fn keyed(mut config: OpenAiConfig, key: Option<String>) -> OpenAiConfig {
        config.api_key = key.unwrap_or_default();
        config
    }

    // The source replaces the key: one that gives no token fails the
    // request, and the key is never sent in its place.
    fn token_sourced(config: OpenAiConfig, source: Arc<dyn TokenSource>) -> Option<OpenAiConfig> {
        Some(OpenAiConfig {
            token_source: Some(source),
            ..config
        })
    }

    fn transported(config: Self::Config) -> Result<Self::Provider, ProviderError> {
        Self::Provider::with_transport(config, Arc::new(crate::transport::PythonTransport))
    }

    fn built(config: OpenAiConfig) -> Result<Self::Provider, ProviderError> {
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
