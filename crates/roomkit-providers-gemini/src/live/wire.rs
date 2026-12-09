//! The Gemini Developer API's bidirectional JSON protocol.
use super::{GeminiLiveConfig, Result};
use crate::request::contents::function_response_body;
use futures_util::{SinkExt, StreamExt};
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Reopening, Socket, dial, send};
use roomkit_realtime::{RealtimeToolArguments, TranscriptionRole};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use tokio_tungstenite::tungstenite::Message;

use super::{resumption::Resumption, turn::Turn};

pub(super) enum Action {
    Send(Value),
    Audio(Value),
    Input(super::input::Input),
    ToolResult {
        id: String,
        text: String,
        is_error: bool,
        /// The result's images, each a `FunctionResponse` part (RFC §12.4).
        parts: Vec<Value>,
    },
}

pub(super) async fn open(
    config: &GeminiLiveConfig,
    setup: &Value,
    history: &[Value],
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(
        config.url()?.as_str(),
        "x-goog-api-key",
        &config.api_key,
        "Gemini Live",
    )
    .await?;
    send(&mut socket, setup).await?;
    while let Some(message) = socket.next().await.transpose()? {
        if let Message::Close(frame) = message {
            let _flushed = socket.flush().await;
            let reason = frame.map_or_else(String::new, |frame| {
                format!(" ({})", config.diagnostic(&frame.to_string()))
            });
            return Err(format!("Gemini Live closed before setupComplete{reason}").into());
        }
        if let Some(value) = payload(&message, config)? {
            let complete = value
                .get("setupComplete")
                .and_then(Value::as_object)
                .ok_or("expected Gemini Live setupComplete")?;
            let id = complete
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if !history.is_empty() {
                send(
                    &mut socket,
                    &json!({"clientContent":{"turns":history,"turnComplete":false}}),
                )
                .await?;
            }
            return Ok((socket, id));
        }
    }
    Err("Gemini Live closed before setupComplete".into())
}

// Google also sends UTF-8 JSON in binary WebSocket frames.
pub(super) fn payload(message: &Message, config: &GeminiLiveConfig) -> Result<Option<Value>> {
    let value: Value = match message {
        Message::Text(text) => serde_json::from_str(text)?,
        Message::Binary(bytes) => serde_json::from_slice(bytes)?,
        Message::Ping(_) | Message::Pong(_) | Message::Close(_) | Message::Frame(_) => {
            return Ok(None);
        }
    };
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Gemini Live API error");
        return Err(config.diagnostic(message).into());
    }
    Ok(Some(value))
}

pub(super) struct Wire {
    config: Arc<GeminiLiveConfig>,
    turn: Turn,
    resumption: Resumption,
    captions: Option<super::captions::Captions>,
    start_captions: bool,
    audio_started: bool,
    // The function response must carry both the id and the original function name.
    pending: HashMap<String, String>,
}

impl Wire {
    pub(super) fn new(config: Arc<GeminiLiveConfig>, setup: Value, history: Vec<Value>) -> Self {
        Self {
            resumption: Resumption::new(Arc::clone(&config), setup, history),
            start_captions: config.live_captions,
            audio_started: false,
            config,
            turn: Turn::default(),
            captions: None,
            pending: HashMap::new(),
        }
    }

    /// Keeps the finished transcripts among `events`.
    fn remember(&mut self, events: &[Event]) {
        for event in events {
            if let Event::Transcript(role, text, true) = event {
                let role = match role {
                    TranscriptionRole::Assistant => "model",
                    TranscriptionRole::User => "user",
                };
                self.resumption.said(role, text);
            }
        }
    }
}
impl Protocol for Wire {
    type Action = Action;

    fn reopen(&mut self, code: Option<u16>) -> Option<Reopening> {
        self.resumption.open(code)
    }

    fn leaving(&self) -> bool {
        self.resumption.leaving() && self.pending.is_empty() && !self.turn.in_progress()
    }

    fn cut(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        self.turn.cut(&mut events);
        self.remember(&events);
        // Google no longer waits for the results of the calls it made there.
        let calls: Vec<_> = self.pending.drain().map(|(id, _name)| id).collect();
        if !calls.is_empty() {
            events.push(Event::Cancelled(calls));
        }
        events
    }

    fn is_audio(action: &Action) -> bool {
        matches!(action, Action::Audio(_))
    }

    async fn background(&mut self) -> Vec<Event> {
        let Some(captions) = &mut self.captions else {
            return std::future::pending().await;
        };
        if let Some(update) = captions.next().await {
            return self.turn.caption(update);
        }
        self.captions = None;
        let mut events = self.turn.caption(super::captions::Update::SegmentEnd);
        events.push(Event::Error(
            "input_captions_unavailable".into(),
            "Live microphone captions are unavailable for this call.".into(),
        ));
        events
    }

    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        let message = match action {
            Action::Send(value) => {
                self.resumption.update(&value);
                value
            }
            Action::Input(input) => {
                if let super::input::Input::Text { role, text, .. } = &input {
                    self.resumption.said(role, text);
                }
                return input
                    .write(socket, self.audio_started, &self.config.model)
                    .await;
            }
            Action::Audio(value) => {
                self.audio_started = true;
                if std::mem::take(&mut self.start_captions) {
                    self.captions =
                        Some(super::captions::Captions::start(Arc::clone(&self.config)));
                }
                if let Some(captions) = &mut self.captions {
                    captions.offer(&value);
                }
                value
            }
            Action::ToolResult {
                id,
                text,
                is_error,
                parts,
            } => {
                let Some(name) = self.pending.remove(&id) else {
                    return Ok(());
                };
                let mut response = serde_json::Map::from_iter([
                    ("id".to_owned(), json!(id)),
                    ("name".to_owned(), json!(name)),
                    (
                        "response".to_owned(),
                        function_response_body(&text, is_error),
                    ),
                ]);
                if !parts.is_empty() {
                    response.insert("parts".to_owned(), Value::Array(parts));
                }
                json!({"toolResponse":{"functionResponses":[response]}})
            }
        };
        send(socket, &message).await
    }

    fn receive(&mut self, session: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let Some(value) = payload(&message, &self.config)? else {
            return Ok(events);
        };
        self.resumption.receive(&value);
        self.turn.receive(&value, &mut events)?;
        if let Some(calls) = value
            .pointer("/toolCall/functionCalls")
            .and_then(Value::as_array)
        {
            for call in calls {
                let id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("missing Gemini function call id")?;
                let name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("missing Gemini function name")?;
                if self.pending.contains_key(id) {
                    continue;
                }
                let args = match call.get("args") {
                    Some(Value::Object(args)) => RealtimeToolArguments::Object(args.clone()),
                    None => RealtimeToolArguments::Object(serde_json::Map::new()),
                    Some(other) => RealtimeToolArguments::Text(other.to_string()),
                };
                self.turn.finish_input(&mut events);
                self.pending.insert(id.into(), name.into());
                events.push(Event::Tool(id.into(), name.into(), args));
            }
        }
        if let Some(ids) = value
            .pointer("/toolCallCancellation/ids")
            .and_then(Value::as_array)
        {
            let cancelled: Vec<_> = ids
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| self.pending.remove(*id).is_some())
                .map(str::to_owned)
                .collect();
            if !cancelled.is_empty() {
                events.push(Event::Cancelled(cancelled));
            }
        }
        if let Some(meta) = value.get("usageMetadata").and_then(Value::as_object) {
            let tokens = |field| meta.get(field).and_then(Value::as_u64).unwrap_or_default();
            let usage = roomkit::model::Metadata::from_iter([
                ("input_tokens".into(), json!(tokens("promptTokenCount"))),
                (
                    "output_tokens".into(),
                    json!(
                        tokens("responseTokenCount").saturating_add(tokens("thoughtsTokenCount"))
                    ),
                ),
            ]);
            session.set_last_usage(usage.clone());
            events.push(Event::Usage(usage));
        }
        self.remember(&events);
        Ok(events)
    }
}
