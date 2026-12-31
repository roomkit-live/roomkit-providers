//! A local `QwenCloud`: the task protocol over a WebSocket and the HTTPS services.
use axum::{Json, Router, body::Bytes, http::StatusCode, routing::post};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

pub(crate) const KEY: &str = "local-key";

/// Listens for the sockets of a provider.
pub(crate) struct Peer(TcpListener);

impl Peer {
    pub(crate) async fn new() -> Self {
        Self(TcpListener::bind("127.0.0.1:0").await.unwrap())
    }

    pub(crate) fn url(&self) -> String {
        format!("http://{}", self.0.local_addr().unwrap())
    }

    pub(crate) async fn accept(&self) -> Call {
        let (stream, _) = self.0.accept().await.unwrap();
        #[expect(
            clippy::result_large_err,
            reason = "the handshake callback returns the library's own response"
        )]
        let check = |request: &Request, response: Response| {
            assert_eq!(request.uri().path(), "/api-ws/v1/inference");
            assert_eq!(request.headers()["authorization"], format!("Bearer {KEY}"));
            Ok(response)
        };
        Call(accept_hdr_async(stream, check).await.unwrap())
    }
}

/// One socket of a provider.
pub(crate) struct Call(WebSocketStream<TcpStream>);

impl Call {
    /// The next message, or `None` once the provider has left.
    pub(crate) async fn next(&mut self) -> Option<Message> {
        loop {
            match self.0.next().await?.ok()? {
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(_) => return None,
                message @ (Message::Text(_) | Message::Binary(_) | Message::Frame(_)) => {
                    return Some(message);
                }
            }
        }
    }

    pub(crate) async fn command(&mut self) -> Value {
        let message = self.next().await.unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }

    /// Accept the next task and return its ID and settings.
    pub(crate) async fn start(&mut self) -> (String, Value) {
        let command = self.command().await;
        assert_eq!(command["header"]["action"], "run-task");
        assert_eq!(command["header"]["streaming"], "duplex");
        assert_eq!(command["payload"]["task_group"], "audio");
        let id = command["header"]["task_id"].as_str().unwrap().to_owned();
        self.event(&id, "task-started", json!({})).await;
        (id, command["payload"].clone())
    }

    pub(crate) async fn event(&mut self, id: &str, event: &str, payload: Value) {
        self.header(json!({"task_id": id, "event": event}), payload)
            .await;
    }

    pub(crate) async fn fail(&mut self, id: &str, code: &str, message: &str) {
        let header = json!({"task_id": id, "event": "task-failed",
            "error_code": code, "error_message": message});
        self.header(header, json!({})).await;
    }

    async fn header(&mut self, header: Value, payload: Value) {
        let event = json!({"header": header, "payload": payload});
        self.0.send(Message::text(event.to_string())).await.unwrap();
    }

    pub(crate) async fn audio(&mut self, data: &'static [u8]) {
        self.0.send(Message::binary(data)).await.unwrap();
    }

    pub(crate) async fn close(mut self) {
        self.0.close(None).await.unwrap();
    }
}

/// Answers each request with the next reply and keeps the bodies it received.
pub(crate) async fn https(
    path: &'static str,
    replies: Vec<(u16, Value)>,
) -> (String, Arc<Mutex<Vec<Value>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let replies = Arc::new(Mutex::new(replies.into_iter()));
    let answer = move |headers: axum::http::HeaderMap, body: Bytes| async move {
        assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
        seen.lock()
            .unwrap()
            .push(serde_json::from_slice(&body).unwrap());
        let (status, reply) = replies.lock().unwrap().next().unwrap();
        (StatusCode::from_u16(status).unwrap(), Json(reply))
    };
    let app = Router::new()
        .route(path, post(answer))
        .layer(axum::extract::DefaultBodyLimit::disable());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, requests)
}
