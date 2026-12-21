//! RoomKit's generic webhook: its configuration, how its provider is built
//! and posts a body, its webhook reader, and the names `RoomKit` knows it
//! by.

use std::future::Future;
use std::net::SocketAddr;

use roomkit::ChannelError;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, ProviderResult};
use roomkit_providers_webhook::{HttpProviderConfig, RoomKitEnvelope, parse_http_webhook};
use serde::Deserialize;
use serde_json::Value;

use crate::http_vendor::{HttpVendor, Resolve};
use crate::sms_vendor::Keys;

/// RoomKit's generic webhook provider.
#[derive(Debug)]
pub(crate) struct WebhookHttp;

impl HttpVendor for WebhookHttp {
    type Config = HttpProviderConfig;
    type Provider = roomkit_providers_webhook::WebhookHttp;

    const NAME: &'static str = "webhook";
    const RECORDED_AS: &'static str = "WebhookHTTPProvider";
    const LABEL: &'static str = "webhook";

    fn read(form: &Value, resolve: Option<Resolve<'_>>) -> Result<HttpProviderConfig, String> {
        match resolve {
            Some(resolve) => HttpProviderConfig::read_resolved_by(form, resolve),
            None => HttpProviderConfig::deserialize(form).map_err(|refused| refused.to_string()),
        }
    }

    fn keyed(mut config: HttpProviderConfig, keys: &Keys) -> HttpProviderConfig {
        config.secret = keys.get("secret").cloned().flatten();
        config
    }

    fn built(
        config: HttpProviderConfig,
        resolve: Option<Resolve<'_>>,
        transport: bool,
    ) -> Result<Self::Provider, ProviderError> {
        if transport {
            return Self::Provider::with_transport(
                config,
                std::sync::Arc::new(crate::transport::PythonTransport),
            );
        }
        match resolve {
            Some(resolve) => {
                Self::Provider::with_shape_resolved_by(config, RoomKitEnvelope, resolve)
            }
            None => Self::Provider::new(config),
        }
    }

    fn replaying(
        provider: Self::Provider,
        fake: SocketAddr,
    ) -> Result<Self::Provider, ProviderError> {
        provider.replaying(fake)
    }

    fn post<'a>(
        provider: &'a Self::Provider,
        body: &'a str,
        headers: &'a [(String, String)],
    ) -> impl Future<Output = ProviderResult> + Send + 'a {
        provider.post(body, headers)
    }

    fn webhook(payload: &Metadata, channel_id: &ChannelId) -> Result<InboundMessage, ChannelError> {
        parse_http_webhook(payload, channel_id).map_err(ChannelError::from)
    }
}
