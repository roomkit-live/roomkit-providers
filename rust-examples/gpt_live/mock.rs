//! Local GPT-Live wire peer. Echo the resampled PCM so a check can identify each reply.
use futures_util::{SinkExt, StreamExt};
use roomkit::ChannelError;
use roomkit_providers_openai::live::{HostedReasoning, OpenAiLiveConfig};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

pub(super) async fn endpoint() -> Result<(TcpListener, OpenAiLiveConfig), ChannelError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut config = OpenAiLiveConfig::hosted("offline", HostedReasoning::new("offline"));
    config.base_url = format!("ws://{}", listener.local_addr()?);
    Ok((listener, config))
}

pub(super) async fn send(
    socket: &mut WebSocketStream<TcpStream>,
    event: Value,
) -> Result<(), ChannelError> {
    socket.send(Message::text(event.to_string())).await?;
    Ok(())
}
pub(super) async fn echo(stream: TcpStream) -> Result<usize, ChannelError> {
    let mut socket = accept_async(stream).await?;
    let mut started = false;
    let mut frames = 0;
    while let Some(frame) = socket.next().await {
        let frame = frame?;
        if !frame.is_text() {
            continue;
        }
        let event: Value = serde_json::from_str(frame.to_text()?)?;
        match event.get("type").and_then(Value::as_str) {
            Some("session.start") if !started => {
                send(
                    &mut socket,
                    json!({"type":"session.started","session":{"id":"offline-call"}}),
                )
                .await?;
                started = true;
            }
            Some("session.input_audio.append") if started => {
                let pcm = event
                    .get("audio")
                    .and_then(Value::as_str)
                    .ok_or("missing input audio")?;
                send(
                    &mut socket,
                    json!({"type":"session.output_audio.delta","delta":pcm}),
                )
                .await?;
                frames += 1;
            }
            Some("session.close") if started => {
                send(&mut socket, json!({"type":"session.closed"})).await?;
                return Ok(frames);
            }
            _ => return Err("unexpected GPT-Live frame in offline echo".into()),
        }
    }
    Err("GPT-Live socket ended before session.close".into())
}
pub(super) async fn listen(listener: TcpListener) -> Result<(), ChannelError> {
    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(error) = echo(stream).await {
                eprintln!("Offline voice peer ended: {error}");
            }
        });
    }
}
