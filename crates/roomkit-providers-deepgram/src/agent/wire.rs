//! Voice Agent has a welcome before settings and can send audio before the ACK.
#![expect(
    clippy::indexing_slicing,
    reason = "JSON reads return null for missing fields and writes target objects validated at setup"
)]
use super::{DeepgramAgentConfig, Result};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use roomkit::voice::VoiceSession;
use roomkit_providers_client::{
    Secrets,
    realtime::{Event, PreparedSocket, Protocol, dial, function_arguments, send},
};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Audio(Bytes),
    Send(Value),
    Result(String, String),
}

pub(super) async fn open(
    c: Arc<DeepgramAgentConfig>,
    setup: Value,
) -> Result<(PreparedSocket, Option<String>)> {
    let mut io = PreparedSocket::new(
        dial(
            &c.base_url,
            "authorization",
            &format!("Token {}", c.api_key),
            "Deepgram Agent",
        )
        .await?,
    );
    let wait = Duration::from_secs(15);
    let welcome = timeout(wait, until(&mut io, "Welcome")).await??;
    send(&mut io.socket, &setup).await?;
    timeout(wait, until(&mut io, "SettingsApplied")).await??;
    Ok((io, welcome["request_id"].as_str().map(str::to_owned)))
}

async fn until(io: &mut PreparedSocket, kind: &str) -> Result<Value> {
    while let Some(frame) = io.socket.next().await.transpose()? {
        if frame.is_close() {
            break;
        }
        if let Message::Text(raw) = &frame {
            let event: Value = serde_json::from_str(raw)?;
            if event["type"] == kind {
                return Ok(event);
            }
            if event["type"] == "Error" {
                // A refusal can echo credentials from the user's endpoint headers.
                return Err(format!("Deepgram rejected the session before {kind}").into());
            }
        }
        io.defer(frame)?;
    }
    Err(format!("Deepgram closed before {kind}").into())
}

pub(super) struct Wire {
    responding: Arc<AtomicBool>,
    started: bool,
    keepalive: Option<Duration>,
    text: String,
    calls: BTreeMap<String, (String, Option<String>)>,
    secrets: Secrets,
}
impl Wire {
    pub(super) fn new(
        responding: Arc<AtomicBool>,
        keepalive: Option<Duration>,
        secrets: Secrets,
    ) -> Self {
        Self {
            responding,
            started: false,
            keepalive,
            text: String::new(),
            calls: BTreeMap::new(),
            secrets,
        }
    }
    fn flush(&mut self, events: &mut Vec<Event>) {
        if !self.text.is_empty() {
            events.push(Event::Transcript(
                Assistant,
                std::mem::take(&mut self.text),
                true,
            ));
        }
    }
    fn begin(&mut self, events: &mut Vec<Event>) {
        if !self.started {
            self.started = true;
            self.responding.store(true, Ordering::Relaxed);
            events.push(Event::Boundary(Assistant, true));
        }
    }
    fn end(&mut self, events: &mut Vec<Event>) {
        self.flush(events);
        self.responding.store(false, Ordering::Relaxed);
        if std::mem::take(&mut self.started) {
            events.push(Event::Boundary(Assistant, false));
        }
    }
    fn caption(&mut self, v: &Value, events: &mut Vec<Event>) {
        let content = v["content"].as_str().unwrap_or_default();
        if v["role"] == "user" {
            events.push(Event::Boundary(User, false));
            self.flush(events);
            if !content.is_empty() {
                events.push(Event::Transcript(User, content.into(), true));
            }
        } else if !content.is_empty() {
            let delta = if self.text.is_empty() {
                content.to_owned()
            } else {
                format!(" {content}")
            };
            self.text.push_str(&delta);
            events.push(Event::Transcript(Assistant, delta, false));
        }
    }
    fn functions(&mut self, v: &Value, events: &mut Vec<Event>) {
        for call in v["functions"].as_array().into_iter().flatten() {
            if call["client_side"] == false {
                continue;
            }
            let id = call["id"].as_str().unwrap_or_default();
            let name = call["name"].as_str().unwrap_or_default();
            if !id.is_empty() {
                let signature = call["thought_signature"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                self.calls
                    .entry(id.to_owned())
                    .or_insert_with(|| (name.into(), signature));
            }
            events.push(Event::Tool(
                id.into(),
                name.into(),
                function_arguments(call),
            ));
        }
    }
}

impl Protocol<PreparedSocket> for Wire {
    type Action = Action;
    fn is_audio(a: &Action) -> bool {
        matches!(a, Action::Audio(_))
    }
    fn silence(&self) -> Option<(Duration, Value)> {
        self.keepalive
            .map(|period| (period, json!({"type":"KeepAlive"})))
    }
    fn cut(&mut self) -> Vec<Event> {
        let mut events = vec![];
        self.end(&mut events);
        if !self.calls.is_empty() {
            events.push(Event::Cancelled(
                std::mem::take(&mut self.calls).into_keys().collect(),
            ));
        }
        events
    }
    fn finish(
        &mut self,
        _: &mut PreparedSocket,
        _: &VoiceSession,
    ) -> impl Future<Output = Vec<Event>> + Send {
        std::future::ready(self.cut())
    }
    async fn write(&mut self, io: &mut PreparedSocket, a: Action) -> Result<()> {
        match a {
            Action::Audio(bytes) => {
                timeout(
                    Duration::from_secs(10),
                    io.socket.send(Message::Binary(bytes)),
                )
                .await??;
            }
            Action::Send(v) => send(&mut io.socket, &v).await?,
            Action::Result(id, content) => {
                if let Some((name, signature)) = self.calls.remove(&id) {
                    let mut response = json!({"type":"FunctionCallResponse","id":id,"name":name,"content":content});
                    if let Some(sig) = signature {
                        response["thought_signature"] = sig.into();
                    }
                    send(&mut io.socket, &response).await?;
                }
            }
        }
        Ok(())
    }
    fn receive(&mut self, _: &VoiceSession, msg: Message) -> Result<Vec<Event>> {
        let mut events = vec![];
        match msg {
            Message::Binary(bytes) if !bytes.is_empty() => {
                self.begin(&mut events);
                events.push(Event::Audio(bytes));
            }
            Message::Text(raw) => {
                let v: Value = serde_json::from_str(&raw)?;
                match v["type"].as_str() {
                    Some("UserStartedSpeaking") => {
                        self.end(&mut events);
                        events.push(Event::Boundary(User, true));
                    }
                    Some("AgentStartedSpeaking") => self.begin(&mut events),
                    Some("AgentAudioDone") => self.end(&mut events),
                    Some("ConversationText") => self.caption(&v, &mut events),
                    Some("FunctionCallRequest") => self.functions(&v, &mut events),
                    Some("Error") => return Err("Deepgram ended the voice agent session".into()),
                    Some("Warning" | "InjectionRefused") => events.push(Event::Error(
                        self.secrets
                            .clean(v["code"].as_str().unwrap_or("warning"), 64),
                        "Deepgram voice agent warning".into(),
                    )),
                    _ => {}
                }
            }
            Message::Binary(_)
            | Message::Ping(_)
            | Message::Pong(_)
            | Message::Close(_)
            | Message::Frame(_) => {}
        }
        Ok(events)
    }
}
