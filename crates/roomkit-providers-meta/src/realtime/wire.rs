//! Meta Model API WebSocket frames. Only the opening frame is unwrapped.
mod events;
use super::{MetaDelegation, Result, delegation::Steps};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use futures_util::StreamExt;
use roomkit::voice::VoiceSession;
use roomkit_core::rules::transcript::quoted;
use roomkit_providers_client::{
    Secrets,
    realtime::{Event, Protocol, Socket, dial_with_header, send},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio_tungstenite::tungstenite::Message;

pub(super) async fn open(
    url: String,
    setup: Value,
    secrets: Secrets,
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial_with_header(&url, None, "Meta Realtime").await?;
    send(&mut socket, &setup).await?;
    while let Some(frame) = socket.next().await.transpose()? {
        let text = match frame {
            Message::Text(text) => text,
            Message::Close(_) => break,
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                continue;
            }
        };
        let event: Value = serde_json::from_str(&text)?;
        let msg = event
            .get("message")
            .ok_or("Muse handshake missing message")?;
        match event.get("type").and_then(Value::as_str) {
            Some("session.created") => {
                let id = msg
                    .pointer("/session/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                return Ok((socket, id));
            }
            Some("error") => {
                let (_, reason) = error(msg, &secrets);
                return Err(format!("Muse rejected the handshake: {reason}").into());
            }
            _ => return Err("expected Muse session.created".into()),
        }
    }
    Err("Muse closed before session.created".into())
}

fn error(msg: &Value, secrets: &Secrets) -> (String, String) {
    let e = &msg["error"];
    let code = e["code"]
        .as_str()
        .or_else(|| e["type"].as_str())
        .unwrap_or("error");
    let reason = e["message"].as_str().unwrap_or("Muse rejected an event");
    (secrets.clean(code, 96), secrets.clean(reason, 512))
}

fn event(message: &Value) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let kind = &message["type"];
    json!({"event_id":format!("rk_{id}"),"type":kind,"message":message})
}
fn audio(pcm: &[u8]) -> Value {
    event(&json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(pcm)}))
}

pub(super) enum Action {
    Audio(Bytes),
    Commit,
    Cancel,
    Text(Vec<String>, bool),
    Delegation(String, String, bool),
    Tool(String, String),
}

// The API accepts up to 1024 tokens per item. Use a conservative UTF-8 byte
// budget, with space for quotes and instructions. Prefer sentence boundaries.
fn chunks(mut text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    while text.len() > 900 {
        let (head, _) = text.split_at(text.floor_char_boundary(900));
        let n = head
            .rfind(['.', '?', '!', '\n'])
            .filter(|n| *n >= 450)
            .map(|n| n + 1)
            .or_else(|| head.rfind(' ').filter(|n| *n >= 450).map(|n| n + 1))
            .unwrap_or(head.len());
        let (chunk, rest) = text.split_at(n);
        out.push(chunk);
        text = rest;
    }
    if !text.is_empty() {
        out.push(text);
    }
    out
}
impl Action {
    pub(super) fn instruction(role: &str, text: &str, speak: bool) -> Self {
        // Muse rejects user-message items. Quote untrusted content separately
        // inside each developer instruction so it cannot escape into the next one.
        let instructions = chunks(text)
            .into_iter()
            .map(|part| match role {
                "system" => part.to_owned(),
                "assistant" => format!(
                    "Say this to the user as your next words: {}",
                    quoted(part, usize::MAX)
                ),
                _ => format!(
                    "The user sent this message. Respond to it as user input: {}",
                    quoted(part, usize::MAX)
                ),
            })
            .collect();
        Self::Text(instructions, speak)
    }
}

pub(super) struct Turn {
    active: Arc<AtomicBool>,
    mode: MetaDelegation,
    server_vad: bool,
    buffered: bool,
    interrupted: bool,
    secrets: Secrets,
    steps: Steps,
}
impl Turn {
    pub(super) fn new(
        active: Arc<AtomicBool>,
        mode: MetaDelegation,
        server_vad: bool,
        secrets: Secrets,
    ) -> Self {
        Self {
            active,
            mode,
            server_vad,
            buffered: false,
            interrupted: false,
            secrets,
            steps: Steps::default(),
        }
    }
}

async fn items(
    socket: &mut Socket,
    items: impl Iterator<Item = Value> + Send,
    speak: bool,
) -> Result<()> {
    for item in items {
        send(
            socket,
            &event(&json!({"type":"conversation.item.create","item":item})),
        )
        .await?;
    }
    if speak {
        send(socket, &event(&json!({"type":"response.create"}))).await?;
    }
    Ok(())
}

fn instruction(text: &str) -> Value {
    json!({"type":"instruction","role":"developer","content":[{"type":"input_text","text":text}]})
}

impl Protocol for Turn {
    type Action = Action;
    fn is_audio(action: &Action) -> bool {
        matches!(action, Action::Audio(_))
    }
    fn silence(&self) -> Option<(Duration, Value)> {
        // Retain the audio clock while the microphone is muted.
        Some((Duration::from_millis(100), audio(&[0; 4800])))
    }
    fn cut(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        self.steps.cut(&mut out);
        self.end(&mut out);
        out
    }
    fn receive(&mut self, _session: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let Message::Text(text) = message else {
            return Ok(Vec::new());
        };
        self.events(&serde_json::from_str(&text)?)
    }
    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        match action {
            Action::Audio(data) => {
                self.buffered |= data.iter().any(|b| *b != 0);
                send(socket, &audio(&data)).await?;
            }
            Action::Commit => {
                // A silent/duplicate commit can terminate a manual session.
                if !self.server_vad && std::mem::take(&mut self.buffered) {
                    send(socket, &event(&json!({"type":"input_audio_buffer.commit"}))).await?;
                }
            }
            Action::Cancel => {
                if self.active.load(Ordering::Acquire) && !self.interrupted {
                    self.interrupted = true;
                    send(socket, &event(&json!({"type":"response.cancel"}))).await?;
                }
            }
            Action::Text(parts, speak) => {
                items(socket, parts.iter().map(|text| instruction(text)), speak).await?;
            }
            Action::Delegation(id, text, spoken) => {
                let outputs = chunks(&text).into_iter().map(|part| {
                    if spoken {
                        json!({
                            "type": "commentary",
                            "role": "delegation_output",
                            "delegation_id": id,
                            "content": [{"type": "input_text", "text": part}]
                        })
                    } else {
                        instruction(&format!(
                            "Silent backend progress, for context only: {}",
                            quoted(part, usize::MAX)
                        ))
                    }
                });
                items(socket, outputs, spoken).await?;
            }
            Action::Tool(id, result) => {
                let outputs = self.steps.answer(&id, result);
                if !outputs.is_empty() {
                    for (call_id, value) in outputs {
                        let output = event(&json!({
                            "type": "delegation.item.create",
                            "item": {
                                "type": "function_call_output",
                                "call_id": call_id,
                                "output": {"type": "text", "value": value}
                            }
                        }));
                        send(socket, &output).await?;
                    }
                    send(
                        socket,
                        &event(&json!({"type":"delegation.response.create"})),
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }
}
