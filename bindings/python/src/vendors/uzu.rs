//! Uzu's on-device provider.

use std::net::SocketAddr;

use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_providers_client::ReplayWaits;
use roomkit_providers_uzu::UzuConfig;

use crate::vendor::Vendor;

#[derive(Debug)]
pub(crate) struct Uzu;

impl Vendor for Uzu {
    type Config = UzuConfig;
    type Provider = roomkit_providers_uzu::Uzu;

    const NAME: &'static str = "uzu";
    const RECORDED_AS: &'static str = "uzu";
    const LABEL: &'static str = "uzu";

    fn keyed(config: UzuConfig, _: Option<String>) -> UzuConfig {
        config
    }
    fn label(provider: &Self::Provider) -> &str {
        provider.label()
    }
    fn built(config: UzuConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        _: Self::Provider,
        _: SocketAddr,
        _: f64,
    ) -> Result<(Self::Provider, ReplayWaits), ProviderError> {
        Err(ProviderError::new(
            "Uzu runs in process and has no HTTP replay endpoint",
            ProviderErrorOptions {
                provider: Self::LABEL.into(),
                ..Default::default()
            },
        ))
    }
}
