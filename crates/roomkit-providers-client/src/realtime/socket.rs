//! Authenticated WebSocket using the same TLS roots as the HTTP providers.
use futures_util::SinkExt;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Error, Message, client::IntoClientRequest, http::HeaderValue},
};

/// HTTP status of a refused WebSocket upgrade, without the request or its headers.
#[derive(Debug)]
pub struct UpgradeRefusal {
    provider: String,
    pub status: reqwest::StatusCode,
}
impl std::fmt::Display for UpgradeRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} WebSocket handshake refused ({})",
            self.provider, self.status
        )
    }
}
impl std::error::Error for UpgradeRefusal {}

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub async fn dial(
    url: &str,
    header: &'static str,
    credential: &str,
    provider: &str,
) -> Result<Socket, roomkit::ChannelError> {
    dial_with_header(url, Some((header, credential)), provider).await
}

/// Open a configured WebSocket, optionally authenticating it.
pub async fn dial_with_header(
    url: &str,
    header: Option<(&'static str, &str)>,
    provider: &str,
) -> Result<Socket, roomkit::ChannelError> {
    dial_with_protocol(url, header, None, provider).await
}

/// Authenticate a WebSocket and optionally negotiate a protocol.
///
/// # Errors
/// Fails when the peer refuses the upgrade or a required protocol.
pub async fn dial_with_protocol(
    url: &str,
    header: Option<(&'static str, &str)>,
    protocol: Option<&'static str>,
    provider: &str,
) -> Result<Socket, roomkit::ChannelError> {
    dial_with_headers(url, header.as_slice(), protocol, provider).await
}

/// Open a socket with service-specific authentication and model headers.
///
/// # Errors
/// An invalid URL, header or rejected handshake prevents the connection.
pub async fn dial_with_headers(
    url: &str,
    headers: &[(&'static str, &str)],
    protocol: Option<&'static str>,
    provider: &str,
) -> Result<Socket, roomkit::ChannelError> {
    let mut request = url
        .into_client_request()
        .map_err(|_| format!("invalid {provider} WebSocket URL"))?;
    for &(header, credential) in headers {
        let mut auth =
            HeaderValue::from_str(credential).map_err(|_| format!("invalid {provider} API key"))?;
        auth.set_sensitive(true);
        request.headers_mut().insert(header, auth);
    }
    if let Some(name) = protocol {
        request
            .headers_mut()
            .insert("sec-websocket-protocol", HeaderValue::from_static(name));
    }
    let connector = if request.uri().scheme_str() == Some("wss") {
        let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
        Some(Connector::Rustls(Arc::new(tls)))
    } else {
        None
    };
    let (socket, _response) = connect_async_tls_with_config(request, None, false, connector)
        .await
        .map_err(|error| -> roomkit::ChannelError {
            match error {
                Error::Http(response) => UpgradeRefusal {
                    provider: provider.into(),
                    status: response.status(),
                }
                .into(),
                Error::Io(io) => {
                    format!("{provider} WebSocket connection failed ({})", io.kind()).into()
                }
                Error::Tls(_) => format!("{provider} TLS handshake failed").into(),
                Error::ConnectionClosed
                | Error::AlreadyClosed
                | Error::Capacity(_)
                | Error::Protocol(_)
                | Error::WriteBufferFull(_)
                | Error::Utf8(_)
                | Error::AttackAttempt
                | Error::Url(_)
                | Error::HttpFormat(_) => format!("{provider} WebSocket handshake failed").into(),
            }
        })?;
    Ok(socket)
}

/// Parse a TLS endpoint or a cleartext loopback address for a local peer.
pub fn websocket_url(
    endpoint: &str,
    provider: &str,
) -> Result<reqwest::Url, roomkit::ChannelError> {
    let url = reqwest::Url::parse(endpoint)?;
    let loopback = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if !(url.scheme() == "wss" || url.scheme() == "ws" && loopback)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(
            format!("{provider} requires a secure WebSocket or local loopback endpoint").into(),
        );
    }
    Ok(url)
}

/// Send one JSON event within the realtime write timeout.
///
/// # Errors
/// Returns the socket error or the elapsed timeout.
pub async fn send(socket: &mut Socket, event: &Value) -> super::Result<()> {
    tokio::time::timeout(
        Duration::from_secs(15),
        socket.send(Message::text(event.to_string())),
    )
    .await??;
    Ok(())
}
