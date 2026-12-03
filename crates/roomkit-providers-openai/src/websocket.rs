//! Authenticated WebSocket transport shared by OpenAI voice providers.
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Error, client::IntoClientRequest, http::HeaderValue},
};

pub(crate) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(crate) async fn dial(url: &str, api_key: &str) -> Result<Socket, roomkit::ChannelError> {
    let mut request = url
        .into_client_request()
        .map_err(|_| "invalid OpenAI WebSocket URL")?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {api_key}"))
        .map_err(|_| "invalid OpenAI API key")?;
    auth.set_sensitive(true);
    request.headers_mut().insert("authorization", auth);
    let connector = if request.uri().scheme_str() == Some("wss") {
        let tls = tokio::task::spawn_blocking(roomkit_providers_http::tls_config).await??;
        Some(Connector::Rustls(Arc::new(tls)))
    } else {
        None
    };
    let (socket, _response) = connect_async_tls_with_config(request, None, false, connector)
        .await
        .map_err(|error| match error {
            Error::Http(response) => {
                format!("OpenAI WebSocket handshake refused ({})", response.status())
            }
            Error::Io(io) => format!("OpenAI WebSocket connection failed ({})", io.kind()),
            Error::Tls(_) => "OpenAI TLS handshake failed".into(),
            Error::ConnectionClosed
            | Error::AlreadyClosed
            | Error::Capacity(_)
            | Error::Protocol(_)
            | Error::WriteBufferFull(_)
            | Error::Utf8(_)
            | Error::AttackAttempt
            | Error::Url(_)
            | Error::HttpFormat(_) => "OpenAI WebSocket handshake failed".into(),
        })?;
    Ok(socket)
}
