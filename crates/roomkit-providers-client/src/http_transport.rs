//! Host-owned HTTP dispatch for authenticated requests.
use std::{future::Future, pin::Pin};

use crate::Client;

/// A single attempt. Dropping the future must cancel pending work.
pub type HttpTransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<reqwest::Response, HttpTransportError>> + Send + 'a>>;

/// A trusted application transport. It sees credentials and request content.
/// Use the supplied direct client to retain the provider's timeouts and TLS
/// configuration. Custom clients must enforce timeouts, disable redirects
/// and return an unbuffered response. The provider owns retries.
pub trait HttpTransport: Send + Sync {
    /// Inspect or carry one attempt. Never log the request.
    fn send(&self, client: reqwest::Client, request: reqwest::Request) -> HttpTransportFuture<'_>;
}

/// A policy refusal never triggers a retry or discloses the URL.
#[derive(Debug)]
pub enum HttpTransportError {
    /// The request was rejected before any data left the host.
    Refused,
    /// Connection or pool setup failed before the request could leave.
    NotSent,
    /// A host transport lost the connection without a native error.
    Unavailable,
    /// A host transport's timeout ran out without a native error: it fails
    /// as the default client's own timeout does.
    TimedOut {
        /// Whether it ran out before the request could leave: while a
        /// connection was made or awaited from a pool.
        unsent: bool,
    },
    /// A network error, handled like one from the default client.
    Network(reqwest::Error),
}

impl Client {
    pub(crate) async fn dispatch(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, HttpTransportError> {
        let Some(transport) = &self.transport else {
            return request.send().await.map_err(HttpTransportError::Network);
        };
        let (client, request) = request.build_split();
        let request = request.map_err(HttpTransportError::Network)?;
        transport.send(client, request).await
    }
}
