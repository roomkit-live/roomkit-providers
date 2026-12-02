//! Authenticated WebSocket handshake and session.start exchange.
use super::{OpenAiLiveConfig, Result, events::error_detail};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{
        Error, Message,
        client::IntoClientRequest,
        http::HeaderValue,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(super) fn normal_close() -> CloseFrame {
    CloseFrame {
        code: CloseCode::Normal,
        reason: "".into(),
    }
}

async fn dial(config: &OpenAiLiveConfig<super::LiveReasoning>) -> Result<Socket> {
    let mut request = config
        .base_url
        .as_str()
        .into_client_request()
        .map_err(|_| "invalid GPT-Live WebSocket URL")?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", config.api_key))
        .map_err(|_| "invalid GPT-Live API key")?;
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
            Error::Http(response) => format!(
                "GPT-Live WebSocket handshake refused ({})",
                response.status()
            ),
            Error::Io(io) => format!("GPT-Live WebSocket connection failed ({})", io.kind()),
            Error::Tls(_) => "GPT-Live TLS handshake failed".into(),
            Error::ConnectionClosed
            | Error::AlreadyClosed
            | Error::Capacity(_)
            | Error::Protocol(_)
            | Error::WriteBufferFull(_)
            | Error::Utf8(_)
            | Error::AttackAttempt
            | Error::Url(_)
            | Error::HttpFormat(_) => "GPT-Live WebSocket handshake failed".into(),
        })?;
    Ok(socket)
}
pub(super) async fn handshake(
    config: &OpenAiLiveConfig<super::LiveReasoning>,
    start: Value,
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(config).await?;
    socket.send(Message::text(start.to_string())).await?;
    while let Some(message) = socket.next().await.transpose()? {
        if message.is_close() {
            let _flush = socket.flush().await;
            break;
        }
        let Message::Text(raw) = message else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("error") => {
                let (code, message) = error_detail(&event);
                let _closed = socket.close(Some(normal_close())).await;
                return Err(format!("GPT-Live session failed to start: {code}: {message}").into());
            }
            Some("session.started") => {
                let id = event
                    .pointer("/session/id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                return Ok((socket, id));
            }
            _ => {}
        }
    }
    Err("connection closed before session.started".into())
}
