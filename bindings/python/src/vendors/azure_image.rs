//! `Azure`'s image part: its configuration, how its provider is built, and
//! the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_openai::AzureImageConfig;

use crate::image_vendor::ImageVendor;

/// `Azure`'s image models.
#[derive(Debug)]
pub(crate) struct AzureImage;

impl ImageVendor for AzureImage {
    type Config = AzureImageConfig;
    type Provider = roomkit_providers_openai::AzureImage;

    const NAME: &'static str = "azure";
    const RECORDED_AS: &'static str = "AzureImageProvider";
    const LABEL: &'static str = "azure";

    fn keyed(mut config: AzureImageConfig, key: Option<String>) -> AzureImageConfig {
        config.api_key = key.unwrap_or_default();
        config
    }

    fn built(config: AzureImageConfig) -> Result<Self::Provider, ProviderError> {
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
