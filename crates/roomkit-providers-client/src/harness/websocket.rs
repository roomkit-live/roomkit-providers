//! Scripted, bidirectional JSON over a loopback WebSocket.
use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::{
    WebSocketStream, accept_async,
    tungstenite::{Message, protocol::CloseFrame},
};

/// One JSON message, or the closing handshake that ends a script.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "direction", content = "event", rename_all = "snake_case")]
pub enum Frame {
    /// The next text message must contain this JSON value.
    Client(Value),
    /// Send this JSON value in a text message.
    Server(Value),
    /// Expect the client to initiate the closing handshake.
    ClientClose(Option<Close>),
    /// Initiate a closing handshake with this status and reason.
    ServerClose(Close),
}

/// The status and reason carried in a closing handshake.
#[derive(Clone, Debug, Deserialize)]
pub struct Close {
    /// WebSocket status code.
    pub code: u16,
    /// Peer-provided reason.
    pub reason: String,
}

impl From<&Close> for CloseFrame {
    fn from(close: &Close) -> Self {
        Self {
            code: close.code.into(),
            reason: close.reason.as_str().into(),
        }
    }
}

/// A peer serving scripted sockets. Dropping it cancels its listener.
#[derive(Debug)]
pub struct WebSocketPeer {
    address: SocketAddr,
    task: JoinHandle<Result<(), String>>,
}

impl WebSocketPeer {
    /// Bind a fresh loopback port and serve the frames in their recorded order.
    pub async fn serving(frames: Vec<Frame>) -> Self {
        Self::serving_sockets(vec![frames]).await
    }

    /// As [`Self::serving`], one script for each socket the client opens in turn.
    pub async fn serving_sockets(scripts: Vec<Vec<Frame>>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(30), async {
                for frames in scripts {
                    let (stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
                    let mut socket = accept_async(stream).await.map_err(|e| e.to_string())?;
                    replay(&mut socket, &frames).await?;
                }
                Ok(())
            })
            .await
            .map_err(|_| "WebSocket script timed out".to_owned())?
        });
        Self { address, task }
    }

    /// URL for the provider under test.
    pub fn url(&self) -> String {
        format!("ws://{}", self.address)
    }

    /// Wait for the closing handshake and report the first mismatched frame.
    ///
    /// # Errors
    /// Returns the offending frame number on a mismatch, or a transport,
    /// timeout or task error when the session cannot complete.
    pub async fn finish(mut self) -> Result<(), String> {
        (&mut self.task).await.map_err(|e| e.to_string())?
    }
}

impl Drop for WebSocketPeer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type Socket = WebSocketStream<TcpStream>;

async fn next(socket: &mut Socket) -> Result<Message, String> {
    loop {
        let message = socket
            .next()
            .await
            .ok_or("unexpected end of session")?
            .map_err(|e| e.to_string())?;
        match message {
            Message::Ping(_) => socket.flush().await.map_err(|e| e.to_string())?,
            Message::Pong(_) => {}
            msg @ (Message::Text(_)
            | Message::Binary(_)
            | Message::Close(_)
            | Message::Frame(_)) => return Ok(msg),
        }
    }
}

async fn step(socket: &mut Socket, frame: &Frame) -> Result<(), String> {
    match frame {
        Frame::Client(wanted) => {
            let Message::Text(raw) = next(socket).await? else {
                return Err("expected a JSON text message".into());
            };
            let got: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            if &got != wanted {
                return Err(format!("expected {wanted}, received {got}"));
            }
        }
        Frame::Server(event) => socket
            .send(Message::text(event.to_string()))
            .await
            .map_err(|e| e.to_string())?,
        Frame::ClientClose(close) => {
            if next(socket).await? != Message::Close(close.as_ref().map(CloseFrame::from)) {
                return Err("client closing handshake differs from the script".into());
            }
            socket.flush().await.map_err(|e| e.to_string())?;
        }
        Frame::ServerClose(close) => {
            socket
                .close(Some(CloseFrame::from(close)))
                .await
                .map_err(|e| e.to_string())?;
            if !matches!(next(socket).await?, Message::Close(_)) {
                return Err("expected acknowledgement of the closing handshake".into());
            }
        }
    }
    Ok(())
}

async fn replay(socket: &mut Socket, frames: &[Frame]) -> Result<(), String> {
    for (index, frame) in frames.iter().enumerate() {
        let closes = matches!(frame, Frame::ClientClose(_) | Frame::ServerClose(_));
        if closes != (index + 1 == frames.len()) {
            return Err("the script must end with one closing handshake".into());
        }
        step(socket, frame)
            .await
            .map_err(|e| format!("frame {}: {e}", index + 1))?;
    }
    if frames.is_empty() {
        return Err("empty WebSocket script".into());
    }
    Ok(())
}
