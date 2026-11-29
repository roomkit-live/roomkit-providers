//! SendGrid's part: its configuration, how its provider is built,
//! and the names `RoomKit` knows it by.

use std::net::SocketAddr;

use roomkit_ai::ProviderError;
use roomkit_providers_sendgrid::SendGridConfig;

use crate::email_vendor::EmailVendor;

/// SendGrid's email provider.
#[derive(Debug)]
pub(crate) struct SendGrid;

impl EmailVendor for SendGrid {
    type Config = SendGridConfig;
    type Provider = roomkit_providers_sendgrid::SendGrid;

    const NAME: &'static str = "sendgrid";
    const RECORDED_AS: &'static str = "SendGridProvider";
    const LABEL: &'static str = "sendgrid";

    fn keyed(mut config: SendGridConfig, key: Option<String>) -> SendGridConfig {
        config.api_key = key.unwrap_or_default();
        config
    }

    fn built(config: SendGridConfig) -> Result<Self::Provider, ProviderError> {
        Self::Provider::new(config)
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }
}
