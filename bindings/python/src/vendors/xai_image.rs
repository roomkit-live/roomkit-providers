//! xAI's image part: its configuration, how its provider is built, and the
//! names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_openai::XaiImageConfig;

use crate::image_vendor::ImageVendor;

/// xAI's Grok Imagine models, on its images API.
#[derive(Debug)]
pub(crate) struct XaiImage;

impl ImageVendor for XaiImage {
    type Config = XaiImageConfig;
    type Provider = roomkit_providers_openai::XaiImage;

    const NAME: &'static str = "xai";
    const RECORDED_AS: &'static str = "XAIImageProvider";
    const LABEL: &'static str = "xai";

    fn keyed(mut config: XaiImageConfig, key: Option<String>) -> XaiImageConfig {
        config.api_key = key.unwrap_or_default();
        config
    }

    fn built(config: XaiImageConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn transported(config: Self::Config) -> Result<Self::Provider, ProviderError> {
        Self::Provider::with_transport(
            config,
            std::sync::Arc::new(crate::transport::PythonTransport),
        )
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
        clock: f64,
    ) -> Result<(Self::Provider, ReplayWaits), ProviderError> {
        provider.replaying(fake, clock)
    }
}
