//! Gradium's common WebSocket setup, deadlines and terminal errors.
use futures_util::{SinkExt, StreamExt};
use roomkit::ChannelError;
use roomkit_providers_client::realtime::{Socket, dial, send};
use serde_json::Value;
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

pub(crate) const LATENCY: &str = "roomkit_providers_gradium::latency";
pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) fn endpoint(region: &str, service: &str) -> Result<String, ChannelError> {
    if !matches!(region, "us" | "eu") {
        return Err("Gradium region must be us or eu".into());
    }
    Ok(format!(
        "wss://{region}.api.gradium.ai/api/speech/{service}"
    ))
}

pub(crate) fn loopback(peer: std::net::SocketAddr, service: &str) -> Result<String, ChannelError> {
    if !peer.ip().is_loopback() {
        return Err("the Gradium test endpoint must be loopback".into());
    }
    Ok(format!("ws://{peer}/api/speech/{service}"))
}

pub(crate) fn pcm_rate(rate: u32) -> bool {
    matches!(rate, 8_000 | 16_000 | 22_050 | 24_000 | 44_100 | 48_000)
}

pub(crate) async fn open(
    url: &str,
    key: &str,
    setup: &Value,
    wait: Duration,
) -> Result<(Socket, Value), ChannelError> {
    timeout(wait, async {
        let mut socket = dial(url, "x-api-key", key, "Gradium").await?;
        send(&mut socket, setup).await?;
        let ready = receive(&mut socket).await?;
        if ready.get("type").and_then(Value::as_str) != Some("ready") {
            return Err("Gradium expected ready after setup".into());
        }
        Ok((socket, ready))
    })
    .await
    .map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "timed out opening Gradium speech stream",
        )
    })?
}

pub(crate) async fn write(socket: &mut Socket, message: &Value) -> Result<(), ChannelError> {
    timeout(IO_TIMEOUT, send(socket, message))
        .await
        .map_err(|_| "timed out writing to Gradium")?
}

pub(crate) async fn receive(socket: &mut Socket) -> Result<Value, ChannelError> {
    loop {
        match socket.next().await.transpose()? {
            Some(Message::Text(data)) => {
                let msg: Value = serde_json::from_str(&data)?;
                if msg.get("type").and_then(Value::as_str) == Some("error") {
                    // Free-form upstream messages may echo user input. Report only the category.
                    let reason = msg
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if reason.contains("api key") || reason.contains("unauthorized") {
                        return Err("Gradium refused the API key".into());
                    }
                    if reason.contains("embeddings not found") {
                        return Err("A Gradium voice is unavailable for this model".into());
                    }
                    return Err(format!(
                        "Gradium refused the speech request (code {})",
                        msg.get("code").and_then(Value::as_i64).unwrap_or(0)
                    )
                    .into());
                }
                return Ok(msg);
            }
            None | Some(Message::Close(_)) => {
                return Err("Gradium closed before end_of_stream".into());
            }
            Some(Message::Ping(_)) => socket.flush().await?,
            Some(Message::Pong(_) | Message::Frame(_)) => {}
            Some(Message::Binary(_)) => return Err("Gradium expected a JSON message".into()),
        }
    }
}
