//! Fish Realtime uses GA event names with server-managed continuations and playback.
use crate::{Result, State};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use roomkit::{model::Metadata, voice::VoiceSession};
use roomkit_providers_client::{
    Secrets,
    realtime::{Event, Protocol, Socket, dial, function_arguments, send},
};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, atomic::Ordering},
};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;

pub(super) async fn open(
    url: String,
    key: &str,
    update: Value,
    secrets: Secrets,
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(
        &url,
        "authorization",
        &format!("Bearer {key}"),
        "Fish Audio",
    )
    .await?;
    send(&mut socket, &update).await?;
    let mut id = None;
    while let Some(frame) = socket.next().await.transpose()? {
        match frame {
            Message::Close(_) => break,
            Message::Text(raw) => {
                let event: Value = serde_json::from_str(&raw)?;
                let session_id = || {
                    event
                        .pointer("/session/id")
                        .and_then(Value::as_str)
                        .map(String::from)
                };
                match event.get("type").and_then(Value::as_str) {
                    Some("session.created") => id = session_id(),
                    Some("session.updated") => return Ok((socket, session_id().or(id))),
                    Some("error") => {
                        let (code, message) =
                            error(event.get("error").unwrap_or(&Value::Null), &secrets);
                        return Err(format!("Fish Audio {code}: {message}").into());
                    }
                    _ => {}
                }
            }
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err("Fish Audio closed before session.updated".into())
}

fn error(value: &Value, secrets: &Secrets) -> (String, String) {
    (
        secrets.clean(value["code"].as_str().unwrap_or("error"), 96),
        secrets.clean(
            value["message"]
                .as_str()
                .unwrap_or("Fish Audio request failed"),
            512,
        ),
    )
}

pub(super) enum Action {
    Append(Value),
    Text(Value, bool),
    Output(String, Value),
    Commit,
    Cancel,
    Update(Value, oneshot::Sender<Result<()>>),
}

pub(super) struct Turn {
    state: Arc<State>,
    secrets: Secrets,
    requested: bool,
    pending: HashSet<String>,
    transcript: Option<String>,
    update: Option<oneshot::Sender<Result<()>>>,
}

impl Turn {
    pub(super) fn new(state: Arc<State>, secrets: Secrets) -> Self {
        Self {
            state,
            secrets,
            requested: false,
            pending: HashSet::new(),
            transcript: None,
            update: None,
        }
    }

    fn abandon(&mut self) -> Vec<Event> {
        if self.pending.is_empty() {
            vec![]
        } else {
            vec![Event::Cancelled(self.pending.drain().collect())]
        }
    }

    fn finish(&mut self, session: &VoiceSession, response: &Value) -> Vec<Event> {
        self.state.responding.store(false, Ordering::Release);
        self.requested = false;
        let mut events = Vec::new();
        // On interruption Fish reports all scheduled text, including unheard words.
        let text = self.transcript.take();
        if matches!(response["status"].as_str(), Some("cancelled" | "failed")) {
            events.extend(self.abandon());
            if response["status"] == "failed" {
                let (code, message) = error(
                    response
                        .pointer("/status_details/error")
                        .unwrap_or(&Value::Null),
                    &self.secrets,
                );
                events.push(Event::Error(code, message));
            }
        } else if let Some(text) = text {
            events.push(Event::Transcript(Assistant, text, true));
        }
        if let Some(usage) = response["usage"].as_object() {
            let record = Metadata::from_iter(
                ["input_tokens", "output_tokens", "total_tokens"]
                    .into_iter()
                    .filter_map(|k| Some((k.into(), json!(usage.get(k)?.as_u64()?)))),
            );
            if !record.is_empty() {
                session.set_last_usage(record.clone());
                events.push(Event::Usage(record));
            }
        }
        events.push(Event::Boundary(Assistant, false));
        events
    }

    fn event(&mut self, session: &VoiceSession, v: &Value) -> Result<Vec<Event>> {
        let field = |key: &str| v[key].as_str().unwrap_or_default().to_owned();
        let event = match v["type"].as_str().unwrap_or_default() {
            "session.updated" => {
                if let Some(ack) = self.update.take() {
                    let _sent = ack.send(Ok(()));
                }
                return Ok(vec![]);
            }
            "input_audio_buffer.speech_started" => Event::Boundary(User, true),
            "input_audio_buffer.speech_stopped" => Event::Boundary(User, false),
            "response.created" => {
                self.state.responding.store(true, Ordering::Release);
                self.requested = false;
                Event::Boundary(Assistant, true)
            }
            "response.done" => return Ok(self.finish(session, &v["response"])),
            "response.output_audio.delta" => {
                let pcm = STANDARD
                    .decode(v["delta"].as_str().ok_or("missing Fish Audio delta")?)
                    .map_err(|_| "invalid Fish Audio base64")?;
                if !pcm.len().is_multiple_of(2) {
                    return Err("incomplete Fish Audio PCM16 sample".into());
                }
                Event::Audio(pcm.into())
            }
            "response.output_audio_transcript.delta" => {
                Event::Transcript(Assistant, field("delta"), false)
            }
            "response.output_audio_transcript.done" => {
                self.transcript = Some(field("transcript"));
                return Ok(vec![]);
            }
            "conversation.item.input_audio_transcription.completed" => {
                Event::Transcript(User, field("transcript"), true)
            }
            // arguments.done precedes the item's completion status. Only the latter
            // lets RoomKit distinguish a cut tool call from a complete one.
            "response.output_item.done"
                if v.pointer("/item/type").and_then(Value::as_str) == Some("function_call") =>
            {
                let item = &v["item"];
                let id = item["call_id"].as_str().unwrap_or_default().to_owned();
                if !id.is_empty() {
                    self.pending.insert(id.clone());
                }
                Event::Tool(
                    id,
                    item["name"].as_str().unwrap_or_default().to_owned(),
                    function_arguments(item),
                )
            }
            "error" | "conversation.item.input_audio_transcription.failed" => {
                let (code, message) = error(&v["error"], &self.secrets);
                if v["type"] == "error" {
                    self.requested = false;
                    if (v.pointer("/error/event_id").and_then(Value::as_str) == Some("rk_update")
                        || code == "session_too_large")
                        && let Some(ack) = self.update.take()
                    {
                        let _sent = ack.send(Err(format!("{code}: {message}").into()));
                    }
                }
                Event::Error(code, message)
            }
            _ => return Ok(vec![]),
        };
        Ok(vec![event])
    }
}

impl Protocol for Turn {
    type Action = Action;

    fn receive(&mut self, session: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let Message::Text(raw) = message else {
            return Ok(vec![]);
        };
        self.event(session, &serde_json::from_str(&raw)?)
    }

    fn cut(&mut self) -> Vec<Event> {
        self.abandon()
    }

    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        let busy = self.state.responding.load(Ordering::Acquire) || self.requested;
        match action {
            Action::Append(value) => send(socket, &value).await?,
            Action::Update(value, ack) => {
                if self.update.is_some() {
                    let _sent = ack.send(Err("a Fish Audio update is still pending".into()));
                } else {
                    send(socket, &value).await?;
                    self.update = Some(ack);
                }
            }
            Action::Text(value, respond) => {
                send(socket, &value).await?;
                if respond && !busy && self.pending.is_empty() {
                    send(socket, &json!({"type":"response.create"})).await?;
                    self.requested = true;
                }
            }
            Action::Output(id, value) => {
                if self.pending.remove(&id) {
                    // Fish resumes automatically after the last outstanding result.
                    send(socket, &value).await?;
                }
            }
            Action::Commit => {
                send(socket, &json!({"type":"input_audio_buffer.commit"})).await?;
                send(socket, &json!({"type":"response.create"})).await?;
                self.requested = true;
            }
            Action::Cancel if busy => send(socket, &json!({"type":"response.cancel"})).await?,
            Action::Cancel => {}
        }
        Ok(())
    }
}
