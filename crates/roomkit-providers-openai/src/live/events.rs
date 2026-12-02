//! Server events and the independent quiet periods of the two speakers.
use super::{Result, callbacks::Event, calls::arguments, connection::Connection, lock};
use roomkit_realtime::{DelegationTarget, TranscriptionRole};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Duration};
use tokio::{sync::mpsc, time::Instant};

#[derive(Default)]
struct Turn {
    deadline: Option<Instant>,
    text: String,
}

pub(super) struct Events {
    tx: mpsc::Sender<Event>,
    user: Turn,
    assistant: Turn,
    gap: Duration,
    ending: bool,
}
impl Events {
    pub(super) fn new(tx: mpsc::Sender<Event>, gap: Duration) -> Self {
        Self {
            tx,
            user: Turn::default(),
            assistant: Turn::default(),
            gap,
            ending: false,
        }
    }
    /// Backpressure while the host dispatches callbacks. A received event can
    /// publish a boundary and its payload. Leave room for timer and close events.
    pub(super) async fn writable(&self) -> Result<()> {
        drop(
            self.tx
                .reserve_many(14)
                .await
                .map_err(|_| "GPT-Live callback worker closed")?,
        );
        Ok(())
    }
    pub(super) fn push(&self, event: Event) -> Result<()> {
        // A stalled host must not allow unbounded buffering of a live audio stream.
        // Keep room for a terminal error, both final transcripts and both
        // boundaries, and the cancellation of the remaining calls.
        if !self.ending && self.tx.capacity() <= 6 {
            return Err("GPT-Live callback queue is full".into());
        }
        self.tx
            .try_send(event)
            .map_err(|_| "GPT-Live callback queue unavailable".into())
    }
    pub(super) fn ending(&mut self) {
        self.ending = true;
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        [self.user.deadline, self.assistant.deadline]
            .into_iter()
            .flatten()
            .min()
    }
    fn turn(&mut self, role: TranscriptionRole) -> &mut Turn {
        match role {
            TranscriptionRole::User => &mut self.user,
            TranscriptionRole::Assistant => &mut self.assistant,
        }
    }
    fn feed(&mut self, c: &Connection, role: TranscriptionRole, text: &str) -> Result<()> {
        let deadline = Instant::now() + self.gap;
        let turn = self.turn(role);
        let opened = turn.deadline.replace(deadline).is_none();
        turn.text.push_str(text);
        if opened {
            if role == TranscriptionRole::Assistant {
                c.responding.store(true, Ordering::Release);
            }
            self.push(Event::Boundary(role, true))?;
        }
        if !text.is_empty() {
            self.push(Event::Transcript(role, text.to_owned(), false))?;
        }
        Ok(())
    }
    pub(super) fn finish_turns(&mut self, c: &Connection, all: bool) -> Result<()> {
        for role in [TranscriptionRole::User, TranscriptionRole::Assistant] {
            let turn = self.turn(role);
            if turn.deadline.is_some_and(|d| all || d <= Instant::now()) {
                let text = std::mem::take(&mut turn.text);
                turn.deadline = None;
                if !text.trim().is_empty() {
                    self.push(Event::Transcript(role, text.trim().to_owned(), true))?;
                }
                if role == TranscriptionRole::Assistant {
                    c.responding.store(false, Ordering::Release);
                }
                self.push(Event::Boundary(role, false))?;
            }
        }
        Ok(())
    }
    fn usage(&self, c: &Connection, key: &str, value: Value) -> Result<()> {
        let mut usage = c.session.last_usage();
        usage.insert(key.into(), value);
        c.session.set_last_usage(usage.clone());
        self.push(Event::Usage(usage))
    }
    pub(super) async fn handle(&mut self, c: &Connection, event: &Value) -> Result<bool> {
        let kind = string(event, "type");
        let delta = string(event, "delta");
        match kind {
            "session.output_audio.delta" if !delta.is_empty() => {
                let Ok(bytes) = c.format.decode(delta) else {
                    tracing::warn!("Invalid GPT-Live audio delta");
                    return Ok(false);
                };
                if super::audio::active(&bytes) {
                    self.feed(c, TranscriptionRole::Assistant, "")?;
                }
                self.push(Event::Audio(bytes.into()))?;
            }
            "session.input_transcript.delta" if !delta.is_empty() => {
                self.feed(c, TranscriptionRole::User, delta)?;
            }
            "session.output_transcript.delta" if !delta.is_empty() => {
                self.feed(c, TranscriptionRole::Assistant, delta)?;
            }
            "session.usage.updated" | "session.closed" => {
                if let Some(seconds) = event.pointer("/usage/seconds").and_then(Value::as_f64) {
                    self.usage(c, "live_seconds", json!(seconds))?;
                }
            }
            "session.delegation.created" => {
                let delegation = &event["delegation"];
                let id = string(delegation, "id");
                let target = match string(delegation, "target") {
                    "client" => Some(DelegationTarget::Integrator),
                    "responses" => Some(DelegationTarget::Hosted),
                    _ => None,
                };
                if let Some(target) = target.filter(|_| !id.is_empty()) {
                    self.push(Event::Delegation(id.into(), target))?;
                }
            }
            "response.event" => self.backend(c, event).await?,
            "error" if !*c.close.borrow() => {
                let (code, message) = error_detail(event);
                self.push(Event::Error(code, message))?;
            }
            _ => {}
        }
        Ok(kind == "session.closed")
    }
    async fn backend(&self, c: &Connection, outer: &Value) -> Result<()> {
        let key = outer["delegation_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("uncorrelated");
        let inner = &outer["event"];
        let kind = string(inner, "type");
        match kind {
            "response.created" => lock(&c.calls).created(key),
            "response.output_item.done"
                if inner.pointer("/item/type").and_then(Value::as_str) == Some("function_call") =>
            {
                let item = &inner["item"];
                let id = string(item, "call_id");
                lock(&c.calls).book(key, id);
                self.push(Event::Tool(
                    id.into(),
                    string(item, "name").into(),
                    arguments(item),
                ))?;
            }
            "response.completed" | "response.failed" | "response.incomplete" => {
                let response = &inner["response"];
                if kind == "response.completed" {
                    if let Some(record) = backend_usage(response, &c.backend_model) {
                        self.usage(c, "backend", record)?;
                    }
                } else {
                    let message = response
                        .pointer("/error/message")
                        .or_else(|| response.pointer("/incomplete_details/reason"))
                        .or_else(|| response.get("status"))
                        .and_then(Value::as_str)
                        .unwrap_or("delegated response did not complete");
                    self.push(Event::Error(kind.into(), message.into()))?;
                }
                let resume = lock(&c.calls).finished(key);
                if resume {
                    c.resume().await?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub(super) fn error_detail(event: &Value) -> (String, String) {
    let error = &event["error"];
    let code = error["code"]
        .as_str()
        .or_else(|| error["type"].as_str())
        .unwrap_or("unknown")
        .to_owned();
    let mut message = error["message"]
        .as_str()
        .unwrap_or("Unknown error")
        .to_owned();
    if let Some(param) = error["param"].as_str() {
        use std::fmt::Write;
        let _result = write!(message, " (param: {param})");
    }
    (code, message)
}

fn backend_usage(response: &Value, model: &str) -> Option<Value> {
    let usage = response.get("usage")?.as_object()?;
    let tokens = |field: &str| usage.get(field).and_then(Value::as_u64).unwrap_or_default();
    let detail = |field: &str, key: &str| {
        usage
            .get(field)
            .and_then(|v| v.get(key))
            .and_then(Value::as_u64)
            .unwrap_or_default()
    };
    Some(json!({
        "model":response.get("model").and_then(Value::as_str).filter(|s|!s.is_empty()).unwrap_or(model),
        "input_tokens":tokens("input_tokens"),
        "output_tokens":tokens("output_tokens"),
        "cached_tokens":detail("input_tokens_details","cached_tokens"),
        "reasoning_tokens":detail("output_tokens_details","reasoning_tokens")
    }))
}
