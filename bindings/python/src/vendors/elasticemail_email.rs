//! Elastic Email's part: its configuration, how its provider is built,
//! and the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_elasticemail::ElasticEmailConfig;

use crate::email_vendor::EmailVendor;

/// Elastic Email's provider.
#[derive(Debug)]
pub(crate) struct ElasticEmail;

impl EmailVendor for ElasticEmail {
    type Config = ElasticEmailConfig;
    type Provider = roomkit_providers_elasticemail::ElasticEmail;

    const NAME: &'static str = "elasticemail";
    const RECORDED_AS: &'static str = "ElasticEmailProvider";
    const LABEL: &'static str = "elasticemail";

    fn keyed(mut config: ElasticEmailConfig, key: Option<String>) -> ElasticEmailConfig {
        config.api_key = key.unwrap_or_default();
        config
    }

    fn built(config: ElasticEmailConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }
}
