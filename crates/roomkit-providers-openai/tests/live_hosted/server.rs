//! Interactive peer for timing, restart, and connection loss tests.
use super::{HostedReasoning, OpenAiLiveConfig, OpenAiLiveProvider};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

pub(super) type Socket = WebSocketStream<TcpStream>;
pub(super) async fn setup(gap: Duration, close: Duration) -> (TcpListener, OpenAiLiveProvider) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut config = OpenAiLiveConfig::hosted("offline", HostedReasoning::new("backend"));
    config.base_url = format!("ws://{}", listener.local_addr().unwrap());
    config.turn_gap = gap;
    config.close_timeout = close;
    (listener, OpenAiLiveProvider::new(config).unwrap())
}
#[expect(
    clippy::result_large_err,
    reason = "The tungstenite handshake callback returns its own HTTP rejection type."
)]
pub(super) async fn accept(listener: &TcpListener) -> (Socket, Value) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = accept_hdr_async(stream, |r: &Request, response: Response| {
        assert_eq!(r.headers().get("authorization").unwrap(), "Bearer offline");
        Ok(response)
    })
    .await
    .unwrap();
    let start = read(&mut socket).await;
    assert_eq!(start["type"], "session.start");
    (socket, start)
}
pub(super) async fn started(socket: &mut Socket, id: &str) {
    send(
        socket,
        json!({"type":"session.started","session":{"id":id}}),
    )
    .await;
}
pub(super) async fn send(socket: &mut Socket, event: Value) {
    socket.send(Message::text(event.to_string())).await.unwrap();
}
pub(super) async fn read(socket: &mut Socket) -> Value {
    let text = socket.next().await.unwrap().unwrap().into_text().unwrap();
    serde_json::from_str(&text).unwrap()
}
pub(super) async fn close(socket: &mut Socket) {
    assert_eq!(read(socket).await, json!({"type":"session.close"}));
    send(socket, json!({"type":"session.closed"})).await;
    assert!(socket.next().await.unwrap().unwrap().is_close());
    socket.flush().await.unwrap();
}
