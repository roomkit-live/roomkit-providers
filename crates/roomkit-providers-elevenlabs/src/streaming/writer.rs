//! Keep the connection alive even while the consumer is rendering a PCM block.
use super::{ChannelError, Socket, Wire};
use futures_util::{SinkExt, stream::SplitSink};
use std::time::Duration;
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};
use tokio_tungstenite::tungstenite::Message;

pub(super) const KEEP_ALIVE: Duration = Duration::from_secs(10);

pub(super) struct Writer {
    input: mpsc::Sender<Option<String>>,
    pub(super) task: JoinHandle<Result<(), ChannelError>>,
}

impl Writer {
    pub(super) fn start(socket: SplitSink<Socket, Message>, wire: Wire, voice: String) -> Self {
        let (input, receiver) = mpsc::channel(16);
        Self {
            input,
            task: tokio::spawn(write(socket, receiver, wire, voice)),
        }
    }

    pub(super) async fn submit(&self, text: Option<String>) -> Result<(), ChannelError> {
        self.input
            .send(text)
            .await
            .map_err(|_| "ElevenLabs text writer closed".into())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn write(
    mut socket: SplitSink<Socket, Message>,
    mut input: mpsc::Receiver<Option<String>>,
    wire: Wire,
    voice: String,
) -> Result<(), ChannelError> {
    loop {
        let command = timeout(KEEP_ALIVE, input.recv()).await;
        let (value, done) = match command {
            Ok(Some(Some(text))) => (wire.text(&text, &voice), false),
            Ok(Some(None)) => (wire.end(), true),
            Ok(None) => return Ok(()),
            Err(_) => (wire.keep_alive(), false),
        };
        timeout(
            Duration::from_secs(15),
            socket.send(Message::text(value.to_string())),
        )
        .await??;
        if done {
            return Ok(());
        }
    }
}
