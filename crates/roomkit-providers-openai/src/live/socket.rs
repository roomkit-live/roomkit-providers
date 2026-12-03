//! Authenticated WebSocket handshake and session.start exchange.
use super::{OpenAiLiveConfig, Result, events::error_detail};
pub(super) use crate::websocket::Socket;
use crate::websocket::dial;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::{
    Message,
    protocol::{CloseFrame, frame::coding::CloseCode},
};
pub(super) fn normal_close() -> CloseFrame {
    CloseFrame {
        code: CloseCode::Normal,
        reason: "".into(),
    }
}

pub(super) async fn handshake(
    config: &OpenAiLiveConfig<super::LiveReasoning>,
    start: Value,
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(&config.base_url, &config.api_key).await?;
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
