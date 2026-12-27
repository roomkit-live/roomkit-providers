//! The agent sends text before audio. End a response on interruption or
//! after quiet audio, once all pending tool calls have been answered.
#![expect(
    clippy::indexing_slicing,
    reason = "Missing keys in a received JSON value read as null"
)]
use super::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{
    Event, PreparedSocket, Protocol, function_arguments, send,
};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, sleep_until};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Audio(Bytes),
    Send(Value),
    Result(String, String, bool),
    Timeout(String),
    Pong,
}

pub(super) struct Wire {
    responding: Arc<AtomicBool>,
    quiet: Duration,
    deadline: Option<Instant>,
    tool_timeout: Option<Duration>,
    calls: BTreeMap<String, Option<Instant>>,
    pings: VecDeque<Value>,
    cancelled: Vec<String>,
    interrupted: Option<u64>,
}

impl Wire {
    pub(super) fn new(
        responding: Arc<AtomicBool>,
        quiet: Duration,
        tool_timeout: Option<Duration>,
    ) -> Self {
        Self {
            responding,
            quiet,
            deadline: None,
            tool_timeout,
            calls: BTreeMap::new(),
            pings: VecDeque::new(),
            cancelled: vec![],
            interrupted: None,
        }
    }
    fn end(&mut self) -> Vec<Event> {
        self.deadline = None;
        if self.responding.swap(false, Ordering::Relaxed) {
            vec![Event::Boundary(Assistant, false)]
        } else {
            vec![]
        }
    }
    fn audio(&mut self, event: &Value) -> Result<Vec<Event>> {
        let id = event["event_id"]
            .as_u64()
            .ok_or("Missing ElevenLabs audio id")?;
        if self.interrupted.is_some_and(|cut| id <= cut) {
            return Ok(vec![]);
        }
        let pcm = STANDARD.decode(
            event["audio_base_64"]
                .as_str()
                .ok_or("Invalid ElevenLabs audio")?,
        )?;
        if pcm.is_empty() {
            return Ok(vec![]);
        }
        if !pcm.len().is_multiple_of(2) {
            return Err("Incomplete ElevenLabs PCM16 sample".into());
        }
        self.deadline = Some(Instant::now() + self.quiet);
        let mut events = vec![];
        if !self.responding.swap(true, Ordering::Relaxed) {
            events.push(Event::Boundary(Assistant, true));
        }
        events.push(Event::Audio(pcm.into()));
        Ok(events)
    }
    fn tool(&mut self, call: &Value) -> Event {
        let id = call["tool_call_id"].as_str().unwrap_or_default();
        let name = call["tool_name"].as_str().unwrap_or_default();
        if !id.is_empty() {
            self.calls
                .entry(id.to_owned())
                .or_insert_with(|| self.tool_timeout.map(|timeout| Instant::now() + timeout));
        }
        // Never merge model parameters into the service's call envelope.
        let args = call.get("parameters").cloned().unwrap_or_else(|| json!({}));
        Event::Tool(
            id.into(),
            name.into(),
            function_arguments(&json!({"arguments":args})),
        )
    }
    fn events(&mut self, v: &Value) -> Result<Vec<Event>> {
        match v["type"].as_str() {
            Some("audio") => self.audio(&v["audio_event"]),
            Some("interruption") => {
                if let Some(id) = v["interruption_event"]["event_id"].as_u64() {
                    self.interrupted = self.interrupted.max(Some(id));
                }
                Ok(self.end())
            }
            Some("ping") => {
                if self.pings.len() >= 64 {
                    return Err("Too many pending ElevenLabs pings".into());
                }
                self.pings.push_back(v["ping_event"]["event_id"].clone());
                Ok(vec![])
            }
            Some("user_transcript") => Ok(vec![
                caption(&v["user_transcription_event"]["user_transcript"], User)?,
                Event::Boundary(User, false),
            ]),
            Some("agent_response") => Ok(vec![caption(
                &v["agent_response_event"]["agent_response"],
                Assistant,
            )?]),
            Some("agent_response_correction") => Ok(vec![caption(
                &v["agent_response_correction_event"]["corrected_agent_response"],
                Assistant,
            )?]),
            Some("client_tool_call") => Ok(vec![self.tool(&v["client_tool_call"])]),
            Some("error") => Err("ElevenLabs ended the conversation".into()),
            _ => Ok(vec![]),
        }
    }
}

fn caption(text: &Value, role: roomkit_realtime::TranscriptionRole) -> Result<Event> {
    Ok(Event::Transcript(
        role,
        text.as_str()
            .ok_or("Invalid ElevenLabs transcript")?
            .trim()
            .to_owned(),
        true,
    ))
}

impl Protocol<PreparedSocket> for Wire {
    type Action = Action;
    fn is_audio(action: &Action) -> bool {
        matches!(action, Action::Audio(_))
    }
    fn scheduled(&self) -> Option<(Instant, Action)> {
        if !self.pings.is_empty() {
            return Some((Instant::now(), Action::Pong));
        }
        self.calls
            .iter()
            .filter_map(|(id, time)| time.map(|t| (t, id)))
            .min_by_key(|(t, _)| *t)
            .map(|(t, id)| (t, Action::Timeout(id.clone())))
    }
    async fn background(&mut self) -> Vec<Event> {
        if !self.cancelled.is_empty() {
            return vec![Event::Cancelled(std::mem::take(&mut self.cancelled))];
        }
        if let Some(deadline) = self.deadline.filter(|_| self.calls.is_empty()) {
            sleep_until(deadline).await;
            return self.end();
        }
        std::future::pending().await
    }
    fn receive(&mut self, _: &VoiceSession, msg: Message) -> Result<Vec<Event>> {
        if let Message::Text(raw) = msg {
            self.events(&serde_json::from_str(&raw)?)
        } else {
            Ok(vec![])
        }
    }
    async fn write(&mut self, io: &mut PreparedSocket, a: Action) -> Result<()> {
        let event = match a {
            Action::Audio(data) => json!({"user_audio_chunk":STANDARD.encode(data)}),
            Action::Send(event) => event,
            Action::Pong => json!({"type":"pong","event_id":self.pings.pop_front()}),
            Action::Result(id, result, error) => {
                if self.calls.remove(&id).is_none() {
                    return Ok(());
                }
                json!({"type":"client_tool_result","tool_call_id":id,"result":result,"is_error":error})
            }
            Action::Timeout(id) => {
                if self.calls.remove(&id).is_none() {
                    return Ok(());
                }
                self.cancelled.push(id.clone());
                json!({"type":"client_tool_result","tool_call_id":id,"result":"Tool call timed out","is_error":true})
            }
        };
        send(&mut io.socket, &event).await
    }
    fn cut(&mut self) -> Vec<Event> {
        let mut events = self.end();
        self.cancelled
            .extend(std::mem::take(&mut self.calls).into_keys());
        if !self.cancelled.is_empty() {
            events.push(Event::Cancelled(std::mem::take(&mut self.cancelled)));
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
}
