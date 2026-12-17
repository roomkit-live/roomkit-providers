//! Gemini Live Duplex 1 on the Live Interactions WebSocket.
mod config;
mod transcripts;

use super::{
    GeminiLiveConfig, GeminiLiveProvider, Result, Settings,
    wire::{Action, payload},
};
use base64::{Engine, engine::general_purpose::STANDARD};
pub(super) use config::{audio, update, video};
use futures_util::StreamExt;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Reopening, Socket, dial, send};
use roomkit_realtime::{ConnectOptions, RealtimeToolArguments};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio_tungstenite::tungstenite::Message;
use transcripts::Transcripts;

impl GeminiLiveProvider {
    pub(super) async fn connect_duplex(
        &self,
        session: Arc<VoiceSession>,
        options: &ConnectOptions,
        settings: Settings,
    ) -> Result<()> {
        let create = config::create(&self.config, options)?;
        let config = Arc::clone(&self.config);
        let id = Arc::new(OnceLock::new());
        let wire = Duplex {
            config: Arc::clone(&config),
            id: Arc::clone(&id),
            transcripts: Transcripts::default(),
            calls: HashMap::new(),
            ended: false,
            draining: false,
        };
        self.sessions
            .start(
                session,
                settings,
                Arc::clone(&self.callbacks),
                async move {
                    let (socket, ack) = open(&config, &create, "interaction.created").await?;
                    let key = required(&ack, "interaction_id")?.to_owned();
                    id.set(key.clone())
                        .map_err(|_| "duplicate Gemini interaction id")?;
                    Ok((socket, Some(key)))
                },
                wire,
            )
            .await
    }
}

async fn open(
    config: &GeminiLiveConfig,
    request: &Value,
    expected: &str,
) -> Result<(Socket, Value)> {
    let mut socket = dial(
        config.url()?.as_str(),
        "x-goog-api-key",
        &config.api_key,
        "Gemini Live Duplex",
    )
    .await?;
    send(&mut socket, request).await?;
    while let Some(message) = socket.next().await.transpose()? {
        if let Message::Close(frame) = message {
            let reason =
                frame.map_or_else(String::new, |frame| config.diagnostic(&frame.to_string()));
            return Err(format!("Gemini closed before {expected} {reason}").into());
        }
        let Some(value) = payload(&message, config)? else {
            continue;
        };
        if required(&value, "event_type")? != expected {
            return Err(format!("expected Gemini {expected}").into());
        }
        return Ok((socket, value));
    }
    Err(format!("Gemini closed before {expected}").into())
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing Gemini Live Duplex {key}").into())
}

struct Duplex {
    config: Arc<GeminiLiveConfig>,
    id: Arc<OnceLock<String>>,
    transcripts: Transcripts,
    // A call survives overlapping speech and a transport reconnect.
    calls: HashMap<String, String>,
    ended: bool,
    draining: bool,
}

impl Duplex {
    fn call(&mut self, value: &Value, events: &mut Vec<Event>) -> Result<()> {
        let id = required(value, "call_id")?;
        let name = required(value, "name")?;
        if self.calls.contains_key(id) {
            return Ok(());
        }
        let args = match value.get("arguments") {
            Some(Value::Object(map)) => RealtimeToolArguments::Object(map.clone()),
            None => RealtimeToolArguments::Object(serde_json::Map::new()),
            Some(other) => RealtimeToolArguments::Text(other.to_string()),
        };
        self.calls.insert(id.into(), name.into());
        events.push(Event::Tool(id.into(), name.into(), args));
        Ok(())
    }

    fn terminal(&mut self, events: &mut Vec<Event>) {
        self.ended = true;
        self.transcripts.finish(events);
        if !self.calls.is_empty() {
            events.push(Event::Cancelled(
                self.calls.drain().map(|(id, _)| id).collect(),
            ));
        }
    }

    fn status(
        &mut self,
        session: &VoiceSession,
        value: &Value,
        kind: &str,
        events: &mut Vec<Event>,
    ) {
        if matches!(kind, "interaction.completed" | "interaction.cancelled") {
            self.terminal(events);
        }
        // These are cumulative seconds and thinking counters for this interaction.
        if let Some(usage) = value.get("usage").and_then(Value::as_object) {
            session.set_last_usage(usage.clone());
            events.push(Event::Usage(usage.clone()));
        }
    }
}

impl Protocol for Duplex {
    type Action = Action;

    fn silence(&self) -> Option<(Duration, Value)> {
        // 100 ms of mono PCM16 at 16 kHz. Do not stall inference on mute or tools.
        Some((Duration::from_millis(100), audio(&[0; 3200])))
    }

    fn is_audio(action: &Action) -> bool {
        matches!(action, Action::Audio(_))
    }

    fn leaving(&self) -> bool {
        self.ended
    }

    fn failed(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        self.terminal(&mut events);
        events
    }

    fn reopen(&mut self, code: Option<u16>) -> Option<Reopening> {
        let draining = std::mem::take(&mut self.draining);
        if self.ended || matches!(code, Some(1007 | 1008)) || (code == Some(1000) && !draining) {
            return None;
        }
        let id = self.id.get()?.clone();
        let config = Arc::clone(&self.config);
        Some(Box::pin(async move {
            let connect = json!({"event_type":"interaction.connect","id":id});
            let (socket, _) = open(&config, &connect, "interaction.connected").await?;
            Ok(socket)
        }))
    }

    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        let message = match action {
            Action::Audio(value) | Action::Send(value) => value,
            Action::Input(_) => {
                return Err("Gemini Live Duplex does not take discrete turns".into());
            }
            Action::ToolResult {
                id, text, is_error, ..
            } => {
                let Some(name) = self.calls.remove(&id) else {
                    return Ok(());
                };
                let result = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
                json!({"event_type":"function_result","call_id":id,"name":name,"is_error":is_error,"result":result})
            }
        };
        send(socket, &message).await
    }

    fn receive(&mut self, session: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let Some(value) = payload(&message, &self.config)? else {
            return Ok(events);
        };
        let kind = required(&value, "event_type")?;
        match kind {
            "output.audio.start" => {
                if value
                    .get("mime_type")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s != "audio/pcm;rate=24000")
                {
                    return Err("unexpected Gemini Live Duplex output audio format".into());
                }
            }
            "output.audio.append" => {
                let bytes = STANDARD.decode(required(&value, "data")?)?;
                if !bytes.len().is_multiple_of(2) {
                    return Err("incomplete Gemini Live Duplex PCM16 sample".into());
                }
                events.push(Event::Audio(bytes.into()));
            }
            "output.transcript.start" | "output.transcript.delta" | "output.transcript.stop" => {
                self.transcripts.receive(kind, &value, &mut events);
            }
            "function_call" => self.call(&value, &mut events)?,
            "interaction.status_update" | "interaction.completed" | "interaction.cancelled" => {
                self.status(session, &value, kind, &mut events);
                if value.get("status").and_then(Value::as_str) == Some("failed") {
                    return Err("Gemini Live Duplex interaction failed".into());
                }
            }
            // Wait for the old socket to close before attaching to the same id.
            "interaction.requires_reconnection" => self.draining = true,
            "error" => return Err("Gemini Live Duplex API error".into()),
            _ => {}
        }
        Ok(events)
    }

    async fn finish(&mut self, socket: &mut Socket, session: &VoiceSession) -> Vec<Event> {
        let mut events = Vec::new();
        if self.ended {
            return events;
        }
        if send(socket, &json!({"event_type":"interaction.complete"}))
            .await
            .is_ok()
        {
            while let Some(Ok(message)) = socket.next().await {
                let Ok(Some(value)) = payload(&message, &self.config) else {
                    if matches!(message, Message::Ping(_) | Message::Pong(_)) {
                        continue;
                    }
                    break;
                };
                let Some(kind) = value.get("event_type").and_then(Value::as_str) else {
                    continue;
                };
                match kind {
                    "interaction.completed" | "interaction.cancelled" => {
                        self.status(session, &value, kind, &mut events);
                        break;
                    }
                    "output.transcript.delta" | "output.transcript.stop" => {
                        self.transcripts.receive(kind, &value, &mut events);
                    }
                    _ => {}
                }
            }
        }
        self.terminal(&mut events);
        events
    }
}
