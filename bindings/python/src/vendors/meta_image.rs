//! Meta's image part: its configuration, how its provider is built, and the
//! names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_openai::MetaImageConfig;

use crate::image_vendor::ImageVendor;

/// Meta's Muse Image, on its images API.
#[derive(Debug)]
pub(crate) struct MetaImage;

impl ImageVendor for MetaImage {
    type Config = MetaImageConfig;
    type Provider = roomkit_providers_openai::MetaImage;

    const NAME: &'static str = "meta";
    const RECORDED_AS: &'static str = "MetaImageProvider";
    const LABEL: &'static str = "meta";

    fn keyed(mut config: MetaImageConfig, key: Option<String>) -> MetaImageConfig {
        config.api_key = key.unwrap_or_default();
        config
    }

    fn built(config: MetaImageConfig) -> Result<Self::Provider, ProviderError> {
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
