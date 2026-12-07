//! The optional transcription socket receives microphone audio only.
use super::{GeminiLiveConfig, Result, wire};
use futures_util::StreamExt;
use roomkit_providers_client::realtime::{Socket, send};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Update {
    Interim(String),
    SegmentEnd,
}

pub(super) struct Captions {
    audio: mpsc::Sender<Value>,
    updates: mpsc::Receiver<Update>,
    stop: Option<oneshot::Sender<()>>,
}

impl Captions {
    pub(super) fn start(config: Arc<GeminiLiveConfig>) -> Self {
        let (audio, frames) = mpsc::channel(128);
        let (tx, updates) = mpsc::channel(16);
        // Dropping the last update sender signals failure to the primary socket.
        let (stop, stopped) = oneshot::channel();
        tokio::spawn(async move {
            let _result = stream(&config, frames, tx, stopped).await;
        });
        Self {
            audio,
            updates,
            stop: Some(stop),
        }
    }

    pub(super) fn offer(&mut self, frame: &Value) {
        // A stalled transcriber must never delay talking to the agent. Dropping arbitrary
        // PCM chunks would produce misleading captions, so disable the preview for this call.
        if self.audio.try_send(frame.clone()).is_err() {
            self.stop.take();
        }
    }

    pub(super) async fn next(&mut self) -> Option<Update> {
        self.updates.recv().await
    }
}

async fn stream(
    config: &GeminiLiveConfig,
    audio: mpsc::Receiver<Value>,
    tx: mpsc::Sender<Update>,
    mut stopped: oneshot::Receiver<()>,
) -> Result<()> {
    let setup = json!({"setup":{
        "model":"models/gemini-3.5-transcribe-live",
        "generationConfig":{"responseModalities":["TEXT"]},
        "inputAudioTranscription":{"mode":"VERBATIM"}
    }});
    let (mut socket, _) = tokio::select! {
        biased;
        _ = &mut stopped => return Ok(()),
        result = tokio::time::timeout(Duration::from_secs(15), wire::open(config, &setup, &[])) => result??,
    };
    let result = tokio::select! {
        biased;
        _ = stopped => Ok(()),
        result = exchange(config, &mut socket, audio, tx) => result,
    };
    let _closed = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    result
}

async fn exchange(
    config: &GeminiLiveConfig,
    socket: &mut Socket,
    mut audio: mpsc::Receiver<Value>,
    tx: mpsc::Sender<Update>,
) -> Result<()> {
    loop {
        tokio::select! {
            frame = audio.recv() => {
                let Some(frame) = frame else { return Ok(()) };
                send(socket, &frame).await?;
            }
            message = socket.next() => {
                let Some(message) = message.transpose()? else { return Ok(()) };
                if matches!(message, Message::Close(_)) { return Ok(()) }
                let Some(value) = wire::payload(&message, config)? else { continue };
                let Some(content) = value.get("serverContent") else { continue };
                if let Some(text) = content.pointer("/interimInputTranscription/text").and_then(Value::as_str) {
                    tx.send(Update::Interim(text.into())).await?;
                }
                if content.get("inputTranscription").is_some() {
                    tx.send(Update::SegmentEnd).await?;
                }
            }
        }
    }
}
