//! `QwenCloud` events. Only completed frontend items may invoke application tools.
use super::{Callbacks, QwenLiveConfig, Result};
use crate::live::callbacks::IN_CALLBACK;
use crate::live::{audio, turns::Turns};
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use futures_util::StreamExt;
use roomkit::voice::VoiceSession;
use roomkit_providers_client::{
    Secrets,
    realtime::{Event, Protocol, Socket, dial, function_arguments, send},
};
use roomkit_realtime::{
    DelegationTarget,
    TranscriptionRole::{Assistant, User},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tokio::time::{sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;

pub(super) enum Action {
    Audio(Bytes),
    Send(Value),
    Result(String, String),
}
pub(super) async fn open(
    config: Arc<QwenLiveConfig>,
    setup: Value,
    session: Arc<VoiceSession>,
    callbacks: Arc<Callbacks>,
) -> Result<(Socket, Option<String>)> {
    let mut socket = dial(
        config.url()?.as_str(),
        "authorization",
        &format!("Bearer {}", config.api_key),
        "Qwen Live",
    )
    .await?;
    send(&mut socket, &setup).await?;
    let id = timeout(
        Duration::from_secs(12),
        handshake(&mut socket, &config, &session, &callbacks),
    )
    .await??;
    Ok((socket, id))
}

async fn handshake(
    socket: &mut Socket,
    config: &QwenLiveConfig,
    session: &Arc<VoiceSession>,
    callbacks: &Callbacks,
) -> Result<Option<String>> {
    let mut id = None;
    while let Some(message) = socket.next().await.transpose()? {
        let Message::Text(raw) = message else {
            if message.is_close() {
                break;
            }
            continue;
        };
        let event: Value = serde_json::from_str(&raw)?;
        let kind = event.get("type").and_then(Value::as_str);
        match kind {
            Some("session.created" | "session.updated") => {
                if let Some(remote) = event
                    .pointer("/session/id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    id = Some(remote.to_owned());
                }
                if kind == Some("session.updated") {
                    let granted = ["/session/idle_timeout_s", "/session/wake_policy"]
                        .iter()
                        .all(|path| event.pointer(path).is_some_and(|v| !v.is_null()));
                    if config.idle_timeout_s.is_some() && !granted {
                        tracing::warn!("Qwen Live did not enable standby");
                    }
                    return Ok(id);
                }
            }
            Some("session.usage.updated") => {
                if let Some(usage) = session_usage(session, &event) {
                    IN_CALLBACK.scope((), callbacks.fire(session, usage)).await;
                }
            }
            Some("error" | "session.closed") => {
                let _closed = timeout(Duration::from_millis(500), socket.close(None)).await;
                return Err(refusal(&event, config).into());
            }
            _ => {}
        }
    }
    Err("Qwen Live closed before session.updated".into())
}

fn refusal(event: &Value, config: &QwenLiveConfig) -> String {
    let secrets = Secrets::of([config.api_key.clone()]);
    let reason = event
        .pointer("/error/message")
        .or_else(|| event.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("Qwen Live setup rejected");
    let diagnostic = reason.to_ascii_lowercase();
    let mut message = if diagnostic.starts_with("tts session.config failed")
        && diagnostic.contains("cuda out of memory")
    {
        "QwenCloud could not start speech synthesis. Its server ran out of GPU memory.".into()
    } else {
        secrets.clean(reason, 200)
    };
    for (path, label) in [
        ("/error/code", "Code"),
        ("/error/details/request_id", "Request ID"),
    ] {
        if let Some(part) = event
            .pointer(path)
            .filter(|v| v.is_string() || v.is_number())
        {
            let rendered = part
                .as_str()
                .map_or_else(|| part.to_string(), str::to_owned);
            let _written = write!(message, " {label}: {}", secrets.clean(&rendered, 100));
        }
    }
    message
}

pub(super) struct Wire {
    secrets: Secrets,
    model: String,
    turns: Turns,
    responding: Arc<AtomicBool>,
    tools: bool,
    by_call: bool,
    reported: BTreeSet<(&'static str, String)>,
    open: BTreeSet<String>,
    delegations: BTreeSet<String>,
    sequence: u64,
    closed: bool,
    billing: Option<Event>,
}
impl Wire {
    pub(super) fn new(config: &QwenLiveConfig, setup: &Value, responding: Arc<AtomicBool>) -> Self {
        Self {
            secrets: Secrets::of([config.api_key.clone()]),
            model: config.backend_model.clone().unwrap_or_default(),
            turns: Turns::new(config.turn_gap),
            responding,
            tools: setup.pointer("/session/tools").is_some_and(Value::is_array),
            by_call: !config.legacy(),
            reported: BTreeSet::new(),
            open: BTreeSet::new(),
            delegations: BTreeSet::new(),
            sequence: 0,
            closed: false,
            billing: None,
        }
    }
    fn tool(&mut self, outer: &Value) -> Option<Event> {
        let event = &outer["event"];
        let item = &event["item"];
        let done = event["type"] == "response.output_item.done";
        if item["type"] != "function_call" || (!done && item["status"] != "completed") {
            return None;
        }
        let id = item["call_id"].as_str().unwrap_or_default();
        let key = if self.by_call && !id.is_empty() {
            ("call", id)
        } else if let Some(item_id) = item["id"].as_str().filter(|id| !id.is_empty()) {
            ("item", item_id)
        } else if !done {
            return None;
        } else if let Some(event_id) = outer["event_id"].as_str().filter(|id| !id.is_empty()) {
            ("event", event_id)
        } else {
            ("call", id)
        };
        if !self.reported.insert((key.0, key.1.into())) {
            return None;
        }
        self.open.insert(id.into());
        Some(Event::Tool(
            id.into(),
            item["name"].as_str().unwrap_or_default().into(),
            function_arguments(item),
        ))
    }
    fn backend(&mut self, s: &VoiceSession, outer: &Value) -> Option<Event> {
        let event = &outer["event"];
        let response = &event["response"];
        match event["type"].as_str()? {
            // A response ends one inference round. The task may take several.
            "task.updated" if event["task_status"] != "completed" => None,
            "task.updated" | "delegation.completed" => {
                self.delegations
                    .remove(outer["delegation_id"].as_str().unwrap_or_default());
                None
            }
            "response.completed" => {
                let mut usage = response["usage"].as_object()?.clone();
                let model = response["model"].as_str().unwrap_or(&self.model);
                usage.insert("model".into(), json!(model));
                Some(usage_update(s, [("backend", usage.into())]))
            }
            kind @ ("response.failed" | "response.incomplete") => {
                let detail = response
                    .get("error")
                    .filter(|v| !v.is_null())
                    .or_else(|| response.get("incomplete_details"));
                let text = detail.map_or_else(|| kind.to_owned(), Value::to_string);
                Some(Event::Error(kind.into(), self.secrets.clean(&text, 512)))
            }
            _ => None,
        }
    }
    fn event(&mut self, s: &VoiceSession, v: &Value) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let delta = v["delta"].as_str().unwrap_or_default();
        match v["type"].as_str() {
            Some("session.output_audio.delta") => {
                let pcm = STANDARD.decode(delta)?;
                if !pcm.len().is_multiple_of(2) {
                    return Err("Qwen returned an incomplete PCM16 sample".into());
                }
                if audio::active(&pcm) {
                    events.extend(self.turns.feed(&self.responding, Assistant, ""));
                }
                events.push(Event::Audio(pcm.into()));
            }
            Some("session.input_transcript.delta" | "session.output_transcript.delta")
                if !delta.is_empty() =>
            {
                let role = if v["type"] == "session.input_transcript.delta" {
                    User
                } else {
                    Assistant
                };
                events.extend(self.turns.feed(&self.responding, role, delta));
            }
            Some("session.delegation.created") => {
                if let Some(id) = v["delegation_id"].as_str().filter(|id| !id.is_empty())
                    && self.delegations.insert(id.into())
                {
                    events.push(Event::Delegation(id.into(), DelegationTarget::Hosted));
                }
            }
            Some("session.event") if self.tools => events.extend(self.tool(v)),
            Some("response.event") => events.extend(self.backend(s, v)),
            Some("session.usage.updated" | "session.closed") => {
                events.extend(session_usage(s, v));
                self.closed = v["type"] == "session.closed";
            }
            // The microphone keeps streaming on standby: only speech wakes it.
            Some("session.paused") => tracing::debug!("Qwen Live is on standby"),
            Some("session.resumed") => tracing::debug!("Qwen Live resumed"),
            Some("error") => events.push(Event::Error(
                self.secrets.clean(
                    v.pointer("/error/code")
                        .and_then(Value::as_str)
                        .unwrap_or("error"),
                    96,
                ),
                self.secrets.clean(
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Qwen Live error"),
                    512,
                ),
            )),
            _ => {}
        }
        Ok(events)
    }
}
fn usage_update(
    s: &VoiceSession,
    updates: impl IntoIterator<Item = (&'static str, Value)>,
) -> Event {
    let mut usage = s.last_usage();
    usage.extend(updates.into_iter().map(|(key, v)| (key.to_owned(), v)));
    s.set_last_usage(usage.clone());
    Event::Usage(usage)
}

/// The session's running totals: each report replaces the one before.
fn session_usage(s: &VoiceSession, event: &Value) -> Option<Event> {
    let mut updates = [
        ("/usage/seconds", "live_seconds"),
        ("/usage/active_seconds", "active_seconds"),
        ("/usage/paused_seconds", "paused_seconds"),
        ("/context_window/usage_ratio", "context_usage_ratio"),
    ]
    .into_iter()
    .filter_map(|(path, key)| Some((key, event.pointer(path).filter(|n| n.is_number())?.clone())))
    .peekable();
    updates.peek()?;
    Some(usage_update(s, updates))
}

impl Protocol for Wire {
    type Action = Action;
    fn receive(&mut self, s: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let Message::Text(raw) = message else {
            return Ok(Vec::new());
        };
        self.event(s, &serde_json::from_str(&raw)?)
    }
    async fn background(&mut self) -> Vec<Event> {
        if let Some(when) = self.turns.deadline() {
            sleep_until(when).await;
            self.turns.finish(&self.responding, false)
        } else {
            std::future::pending().await
        }
    }
    fn leaving(&self) -> bool {
        self.closed
    }
    fn cut(&mut self) -> Vec<Event> {
        let mut events = self.turns.finish(&self.responding, true);
        events.extend(self.billing.take());
        events
    }
    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        let mut value = match action {
            Action::Audio(pcm) => {
                json!({"type":"session.input_audio.append","audio":STANDARD.encode(pcm)})
            }
            Action::Send(event) => event,
            Action::Result(id, output) => {
                if !self.open.remove(&id) {
                    return Ok(());
                }
                json!({"type":"session.item.create","item":{"type":"function_call_output","call_id":id,"output":output}})
            }
        };
        self.sequence += 1;
        value
            .as_object_mut()
            .ok_or("Qwen Live requires an object")?
            .entry("event_id")
            .or_insert_with(|| json!(self.sequence.to_string()));
        send(socket, &value).await
    }
    async fn finish(&mut self, socket: &mut Socket, s: &VoiceSession) -> Vec<Event> {
        // Preserve the caller's last words even when the server never confirms
        // the close. Leave time for callback delivery inside the worker's limit.
        if !self.closed {
            let _result = timeout(Duration::from_millis(1300), self.end(socket, s)).await;
        }
        self.cut()
    }
}

impl Wire {
    async fn end(&mut self, socket: &mut Socket, s: &VoiceSession) -> Result<()> {
        self.write(socket, Action::Send(json!({"type":"session.close"})))
            .await?;
        while let Some(message) = socket.next().await.transpose()? {
            let Message::Text(raw) = message else {
                if message.is_close() {
                    break;
                }
                continue;
            };
            let v: Value = serde_json::from_str(&raw)?;
            // Only transcript tails and usage can affect the final result.
            // In particular, a late function call must not start new work.
            if matches!(
                v.get("type").and_then(Value::as_str),
                Some(
                    "session.input_transcript.delta"
                        | "session.output_transcript.delta"
                        | "session.closed"
                        | "session.usage.updated"
                        | "response.event"
                )
            ) {
                for event in self.event(s, &v)? {
                    if matches!(event, Event::Usage(_)) {
                        self.billing = Some(event);
                    }
                }
                if self.closed {
                    break;
                }
            }
        }
        Ok(())
    }
}
