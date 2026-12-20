//! Translate Sonic content blocks into RoomKit events. An assistant may send
//! speculative text, then audio and separate final sentences for the same turn.
use crate::{Prompt, Result, stream::Wire};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use roomkit::{model::Metadata, voice::VoiceSession};
use roomkit_providers_client::realtime::{
    Event, Incoming, Protocol, Transport, function_arguments,
};
use roomkit_realtime::TranscriptionRole::{self, Assistant, User};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(super) enum Action {
    Audio(Bytes),
    Text(String),
    Output(String, String),
    Cancel,
}

enum Block {
    Text(TranscriptionRole, String),
    Tool(Event),
}

pub(super) struct Turn {
    prompt: Prompt,
    responding: Arc<AtomicBool>,
    speaking: bool,
    explicit_speech: bool,
    muted: bool,
    blocks: BTreeMap<String, Block>,
    pending: BTreeSet<String>,
    local: Vec<Event>,
}

impl Turn {
    pub(super) fn new(prompt: Prompt, responding: Arc<AtomicBool>) -> Self {
        Self {
            prompt,
            responding,
            speaking: false,
            explicit_speech: false,
            muted: false,
            blocks: BTreeMap::new(),
            pending: BTreeSet::new(),
            local: Vec::new(),
        }
    }

    fn speech(&mut self, events: &mut Vec<Event>, active: bool) {
        if self.speaking != active {
            self.speaking = active;
            events.push(Event::Boundary(User, active));
        }
    }

    fn response(&self, events: &mut Vec<Event>, active: bool) {
        if self.responding.swap(active, Ordering::AcqRel) != active {
            events.push(Event::Boundary(Assistant, active));
        }
    }

    fn cancel(&mut self, events: &mut Vec<Event>) {
        self.muted = true;
        self.response(events, false);
        self.blocks
            .retain(|_, block| matches!(block, Block::Text(User, _)));
        if !self.pending.is_empty() {
            events.push(Event::Cancelled(
                std::mem::take(&mut self.pending).into_iter().collect(),
            ));
        }
    }

    fn begin(&mut self, data: &Value, events: &mut Vec<Event>) -> Result<()> {
        if data["type"] != "TEXT" {
            return Ok(());
        }
        let fields = &data["additionalModelFields"];
        let parsed = fields
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        if parsed.as_ref().unwrap_or(fields)["generationStage"] == "SPECULATIVE" {
            return Ok(());
        }
        let role = match data["role"].as_str() {
            Some("USER") => {
                // One completion can span many turns, including a barge-in.
                self.muted = false;
                if !self.explicit_speech {
                    self.speech(events, true);
                }
                User
            }
            Some("ASSISTANT") if !self.muted => Assistant,
            _ => return Ok(()),
        };
        self.blocks.insert(
            field(data, "contentId")?.into(),
            Block::Text(role, String::new()),
        );
        Ok(())
    }

    fn end(&mut self, data: &Value, events: &mut Vec<Event>) -> Result<()> {
        match self.blocks.remove(field(data, "contentId")?) {
            Some(Block::Text(role, text)) => {
                let user = matches!(role, User);
                if !text.is_empty() {
                    events.push(Event::Transcript(role, text, true));
                }
                if user && !self.explicit_speech && data["stopReason"] != "PARTIAL_TURN" {
                    self.speech(events, false);
                } else if !user && data["stopReason"] == "END_TURN" {
                    // The final spoken transcript follows the audio. Sonic 2.5
                    // can defer completionEnd until the entire prompt closes.
                    self.response(events, false);
                }
            }
            Some(Block::Tool(event)) if data["stopReason"] == "TOOL_USE" => {
                if let Event::Tool(id, ..) = &event
                    && self.pending.insert(id.clone())
                {
                    events.push(event);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn event(&mut self, session: &VoiceSession, envelope: &Value) -> Result<Vec<Event>> {
        let (kind, data) = envelope["event"]
            .as_object()
            .filter(|m| m.len() == 1)
            .and_then(|m| m.iter().next())
            .ok_or("invalid Sonic event")?;
        let mut events = Vec::new();
        let interrupt = data["stopReason"] == "INTERRUPTED"
            || (kind == "textOutput"
                && data["content"].as_str().is_some_and(|text| {
                    serde_json::from_str::<Value>(text)
                        .is_ok_and(|v| v.get("interrupted").and_then(Value::as_bool) == Some(true))
                }));
        if interrupt {
            self.speech(&mut events, true);
            self.cancel(&mut events);
        } else {
            match kind.as_str() {
                "completionStart" => self.muted = false,
                "userSpeechStart" | "userSpeechEnd" => {
                    self.explicit_speech = true;
                    self.speech(&mut events, kind == "userSpeechStart");
                }
                "contentStart" => self.begin(data, &mut events)?,
                "textOutput" => {
                    if let Some(Block::Text(_, text)) =
                        self.blocks.get_mut(field(data, "contentId")?)
                    {
                        text.push_str(field(data, "content")?);
                        if text.len() > 1_048_576 {
                            return Err("oversized Sonic transcript".into());
                        }
                    }
                }
                "toolUse" if !self.muted => {
                    let call = Event::Tool(
                        field(data, "toolUseId")?.into(),
                        field(data, "toolName")?.into(),
                        function_arguments(&json!({"arguments":data["content"]})),
                    );
                    self.blocks
                        .insert(field(data, "contentId")?.into(), Block::Tool(call));
                }
                "audioOutput" if !self.muted => {
                    let audio = STANDARD
                        .decode(field(data, "content")?)
                        .map_err(|_| "invalid Sonic audio")?;
                    if !audio.len().is_multiple_of(2) {
                        return Err("incomplete Sonic PCM16 sample".into());
                    }
                    if !audio.is_empty() {
                        if !self.explicit_speech {
                            self.speech(&mut events, false);
                        }
                        self.response(&mut events, true);
                        events.push(Event::Audio(audio.into()));
                    }
                }
                "contentEnd" => self.end(data, &mut events)?,
                "completionEnd" => {
                    self.response(&mut events, false);
                    self.blocks.clear();
                    self.muted = false;
                }
                "usageEvent" => {
                    if let Some(event) = usage(session, data) {
                        events.push(event);
                    }
                }
                _ => {}
            }
        }
        if self.blocks.len() > 128 || self.pending.len() > 128 {
            return Err("too many pending Sonic content blocks".into());
        }
        Ok(events)
    }
}

fn field<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .ok_or_else(|| "missing Sonic event field".into())
}

// Only the delta is billable for this callback. The top-level counts are
// cumulative across the session and would count earlier usage repeatedly.
fn usage(session: &VoiceSession, data: &Value) -> Option<Event> {
    let delta = data.pointer("/details/delta")?;
    let tokens = |side: &str| {
        let counts = delta[side].as_object()?;
        Some(
            counts
                .get("speechTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .saturating_add(
                    counts
                        .get("textTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                ),
        )
    };
    let input = tokens("input").unwrap_or_default();
    let output = tokens("output").unwrap_or_default();
    let total = input.saturating_add(output);
    if total == 0 {
        return None;
    }
    let record = Metadata::from_iter([
        ("input_tokens".into(), json!(input)),
        ("output_tokens".into(), json!(output)),
        ("total_tokens".into(), json!(total)),
    ]);
    session.set_last_usage(record.clone());
    Some(Event::Usage(record))
}

impl Protocol<Wire> for Turn {
    type Action = Action;

    fn is_audio(action: &Action) -> bool {
        matches!(action, Action::Audio(_))
    }

    fn silence(&self) -> Option<(Duration, Value)> {
        Some((
            Duration::from_millis(32),
            self.prompt.audio(&vec![0; self.prompt.frame_bytes]),
        ))
    }

    async fn write(&mut self, socket: &mut Wire, action: Action) -> Result<()> {
        match action {
            Action::Audio(pcm) => {
                for block in pcm.chunks(self.prompt.frame_bytes) {
                    socket.send_json(&self.prompt.audio(block)).await?;
                }
            }
            Action::Text(text) => {
                for event in self.prompt.text(&text, true) {
                    socket.send_json(&event).await?;
                }
            }
            Action::Output(id, result) => {
                if self.pending.remove(&id) {
                    for event in self.prompt.result(&id, &result) {
                        socket.send_json(&event).await?;
                    }
                }
            }
            Action::Cancel => {
                if self.responding.load(Ordering::Acquire) || !self.pending.is_empty() {
                    let mut events = Vec::new();
                    self.cancel(&mut events);
                    self.local.extend(events);
                }
            }
        }
        Ok(())
    }

    async fn background(&mut self) -> Vec<Event> {
        if self.local.is_empty() {
            return std::future::pending().await;
        }
        std::mem::take(&mut self.local)
    }

    fn receive(&mut self, session: &VoiceSession, message: Value) -> Result<Vec<Event>> {
        self.event(session, &message)
    }

    fn cut(&mut self) -> Vec<Event> {
        let mut events = std::mem::take(&mut self.local);
        self.speech(&mut events, false);
        self.cancel(&mut events);
        events
    }

    async fn finish(&mut self, socket: &mut Wire, session: &VoiceSession) -> Vec<Event> {
        for event in self.prompt.finish() {
            if socket.send_json(&event).await.is_err() {
                return Vec::new();
            }
        }
        socket.shutdown().await;
        let mut final_usage = Vec::new();
        while let Ok(Incoming::Frame(frame)) = socket.read().await {
            if let Some(event) = frame
                .pointer("/event/usageEvent")
                .and_then(|data| usage(session, data))
            {
                final_usage.push(event);
            }
        }
        final_usage
    }
}
