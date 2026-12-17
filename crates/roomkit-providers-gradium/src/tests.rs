//! Script the speech protocol on loopback. No vendor access.
mod dialogue;
mod recognition;
mod synthesis;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

type Peer = WebSocketStream<TcpStream>;

async fn listen() -> (TcpListener, std::net::SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}

async fn accept(listener: &TcpListener, service: &str) -> Peer {
    let (tcp, _) = listener.accept().await.unwrap();
    #[expect(
        clippy::result_large_err,
        reason = "tungstenite defines the handshake callback result"
    )]
    accept_hdr_async(tcp, |r: &Request, response: Response| {
        assert_eq!(r.uri().path(), format!("/api/speech/{service}"));
        assert!(r.headers().contains_key("x-api-key"));
        Ok(response)
    })
    .await
    .unwrap()
}

async fn read(ws: &mut Peer) -> Value {
    let msg = ws.next().await.unwrap().unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

async fn send(ws: &mut Peer, msg: Value) {
    ws.send(Message::text(msg.to_string())).await.unwrap();
}
