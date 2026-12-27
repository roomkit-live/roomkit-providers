#![expect(
    clippy::indexing_slicing,
    reason = "JSON reads default to null and writes only target objects built here"
)]
use super::{Result, tools::Tools};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use roomkit::voice::VoiceSession;
use roomkit_providers_client::realtime::{Event, Protocol, Socket, ToolRoundRefusal, send};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

pub(super) enum Action {
    Tick,
    Continue,
    Interrupt,
    Request(Value, &'static str, Receipt),
}
type Receipt = oneshot::Sender<Result<Option<String>>>;
struct Pending {
    expected: &'static str,
    reply: Receipt,
    parent: Option<String>,
}
#[derive(Default)]
pub(super) struct State {
    pub(super) audio: std::sync::Mutex<std::collections::VecDeque<u8>>,
    pub(super) responding: AtomicBool,
}
pub(super) struct Wire {
    state: Arc<State>,
    ready: watch::Sender<bool>,
    tick: Instant,
    pending: HashMap<String, Pending>,
    response: Option<String>,
    requested: Option<String>,
    item: Option<String>,
    bytes: u64,
    speaking: bool,
    tools: Tools,
    continuation: Option<String>,
    terminal: Option<(String, String)>,
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
impl Wire {
    pub(super) fn new(state: Arc<State>, ready: watch::Sender<bool>) -> Self {
        Self {
            state,
            ready,
            tick: Instant::now(),
            pending: HashMap::new(),
            response: None,
            requested: None,
            item: None,
            bytes: 0,
            speaking: false,
            tools: Tools::default(),
            continuation: None,
            terminal: None,
        }
    }
    fn busy(&self) -> bool {
        self.response.is_some() || self.requested.is_some()
    }
    fn advance(&mut self) {
        if !self.busy() && !self.speaking && self.continuation.is_none() {
            self.continuation = self.tools.next();
        }
        if self.continuation.is_some() {
            self.ready.send_replace(false);
        }
        self.state.responding.store(self.busy(), Ordering::Relaxed);
    }
    fn request_id(&mut self) -> String {
        self.ready.send_replace(false);
        let id = Uuid::new_v4().simple().to_string();
        self.requested = Some(id.clone());
        self.state.responding.store(true, Ordering::Relaxed);
        id
    }
    async fn request(
        &mut self,
        socket: &mut Socket,
        mut data: Value,
        expected: &'static str,
        reply: Receipt,
    ) -> Result<()> {
        if reply.is_closed() {
            return Ok(());
        }
        let mut parent = None;
        if expected == "conversation.item.truncated" {
            let Some(item) = &self.item else {
                let _receipt = reply.send(Ok(None));
                return Ok(());
            };
            data["item_id"] = json!(item);
            data["audio_end_ms"] = json!(
                data["audio_end_ms"]
                    .as_u64()
                    .unwrap_or_default()
                    .min(self.bytes / 48)
            );
        }
        if data["item"]["type"] == "function_call_output" {
            parent = self.tools.submit(text(&data["item"]["call_id"]));
            if parent.is_none() {
                let _receipt = reply.send(Ok(None));
                return Ok(());
            }
        }
        let id = if expected == "response.created" {
            if !*self.ready.borrow() || self.busy() || self.speaking {
                let _receipt = reply.send(Ok(Some("typed_turn_busy".into())));
                return Ok(());
            }
            self.request_id()
        } else {
            Uuid::new_v4().simple().to_string()
        };
        data["event_id"] = json!(id);
        self.pending.insert(
            id,
            Pending {
                expected,
                reply,
                parent,
            },
        );
        send(socket, &data).await
    }
    fn acknowledge(&mut self, v: &Value, out: &mut Vec<Event>) {
        let error = v["type"] == "error";
        let id = if error {
            text(&v["error"]["event_id"])
        } else {
            text(&v["prism_request_event_id"])
        };
        if error && self.requested.as_deref() == Some(id) {
            self.requested = None;
        }
        if self
            .pending
            .get(id)
            .is_some_and(|p| error || v["type"] == p.expected)
            && let Some(p) = self.pending.remove(id)
        {
            let refusal = error.then(|| error_code(&v["error"]));
            let result = if let (Some(code), Some(parent)) = (&refusal, p.parent)
                && let Some(Event::Cancelled(ids)) = self.tools.cancel(&parent)
            {
                out.push(Event::Cancelled(ids.clone()));
                Err(ToolRoundRefusal {
                    code: code.clone(),
                    cancelled: ids,
                }
                .into())
            } else {
                Ok(refusal)
            };
            let _receipt = p.reply.send(result);
        }
    }
    fn microphone(&mut self) -> Value {
        let mut frame = [0; 640];
        let mut audio = self
            .state
            .audio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let len = audio.len().min(frame.len());
        for (b, s) in frame.iter_mut().zip(audio.drain(..len)) {
            *b = s;
        }
        drop(audio);
        self.tick = (self.tick + Duration::from_millis(20)).max(Instant::now());
        json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(frame)})
    }
    fn event(&mut self, v: &Value, out: &mut Vec<Event>) -> Result<()> {
        let item = &v["item"];
        match text(&v["type"]) {
            "prism.typed_input.ready" if !self.busy() && !self.speaking => {
                self.ready.send_replace(true);
            }
            "input_audio_buffer.speech_started" => {
                self.speaking = true;
                self.ready.send_replace(false);
                out.push(Event::Boundary(User, true));
            }
            "input_audio_buffer.speech_stopped" => {
                self.speaking = false;
                out.push(Event::Boundary(User, false));
            }
            "conversation.item.input_audio_transcription.delta" => {
                out.push(Event::Transcript(User, text(&v["delta"]).into(), false));
            }
            "conversation.item.input_audio_transcription.completed" => {
                out.push(Event::Transcript(User, text(&v["transcript"]).into(), true));
            }
            "response.created" => {
                self.response = Some(
                    v["response"]["id"]
                        .as_str()
                        .ok_or("Missing Prism response ID")?
                        .into(),
                );
                self.requested = None;
                self.ready.send_replace(false);
                out.push(Event::Boundary(Assistant, true));
            }
            "response.output_item.added"
                if item["type"] == "message" && item["role"] == "assistant" =>
            {
                self.item = item["id"].as_str().map(str::to_owned);
                self.bytes = 0;
            }
            "response.text.delta" => out.push(Event::Transcript(
                Assistant,
                text(&v["delta"]).into(),
                false,
            )),
            "response.text.done" => {
                out.push(Event::Transcript(Assistant, text(&v["text"]).into(), true));
            }
            "response.audio.delta" => {
                let audio = STANDARD.decode(text(&v["delta"]))?;
                if !audio.len().is_multiple_of(2) {
                    return Err("Incomplete Prism PCM16 sample".into());
                }
                self.bytes += audio.len() as u64;
                if !audio.is_empty() {
                    out.push(Event::Audio(audio.into()));
                }
            }
            "response.done" => self.done(&v["response"], out)?,
            "response.function_call_arguments.done" => out.extend(self.tools.call(v)),
            "conversation.item.created" if item["type"] == "function_call_output" => {
                self.tools.receipt(text(&item["call_id"]));
            }
            "error" | "conversation.item.input_audio_transcription.failed" => {
                self.error(&v["error"], out);
            }
            "session.idle_timeout" => {
                self.terminal = Some((
                    "idle_timeout".into(),
                    "Prism closed an idle conversation".into(),
                ));
            }
            _ => {}
        }
        Ok(())
    }
    fn done(&mut self, response: &Value, out: &mut Vec<Event>) -> Result<()> {
        let id = text(&response["id"]);
        if response["usage"].is_object() {
            out.push(Event::Usage(serde_json::from_value(
                response["usage"].clone(),
            )?));
        }
        if self.response.as_deref() == Some(id) {
            self.response = None;
            out.push(Event::Boundary(Assistant, false));
        }
        self.tools.done(id);
        Ok(())
    }
    fn error(&mut self, error: &Value, out: &mut Vec<Event>) {
        if error["scope"] == "tool_roundtrip" {
            out.extend(self.tools.cancel(text(&error["owner"]["response_id"])));
        }
        let code = error_code(error);
        let message = "Prism rejected the request".into();
        if error["scope"] == "session" {
            self.terminal = Some((code, message));
        } else {
            out.push(Event::Error(code, message));
        }
    }
}
fn error_code(error: &Value) -> String {
    error["code"]
        .as_str()
        .filter(|s| {
            s.len() <= 80
                && !s.is_empty()
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .unwrap_or("unknown")
        .to_owned()
}

impl Protocol for Wire {
    type Action = Action;
    fn leaving(&self) -> bool {
        self.terminal.is_some()
    }
    fn terminal_error(&self) -> Option<(String, String)> {
        self.terminal.clone()
    }
    fn cut(&mut self) -> Vec<Event> {
        self.pending.clear();
        self.tools.clear()
    }
    fn scheduled(&self) -> Option<(Instant, Action)> {
        if self.continuation.is_some() && !self.busy() && !self.speaking {
            return Some((Instant::now(), Action::Continue));
        }
        Some((self.tick, Action::Tick))
    }
    async fn background(&mut self) -> Vec<Event> {
        // A timed-out write has an unknown outcome. Retire its round even
        // when the service never sends another frame.
        let id = std::future::poll_fn(|cx| {
            self.pending
                .iter_mut()
                .find_map(|(id, p)| p.reply.poll_closed(cx).is_ready().then(|| id.clone()))
                .map_or(std::task::Poll::Pending, std::task::Poll::Ready)
        })
        .await;
        self.pending
            .remove(&id)
            .and_then(|p| p.parent)
            .and_then(|parent| self.tools.cancel(&parent))
            .into_iter()
            .collect()
    }
    async fn write(&mut self, socket: &mut Socket, action: Action) -> Result<()> {
        let data = match action {
            Action::Request(data, expected, reply) => {
                return self.request(socket, data, expected, reply).await;
            }
            Action::Tick => self.microphone(),
            Action::Interrupt => {
                let Some(id) = &self.response else {
                    return Ok(());
                };
                json!({"type":"response.cancel","response_id":id})
            }
            Action::Continue => {
                json!({"type":"response.create","event_id":self.request_id(),"response":{"metadata":{"prism_cause":"tool_continuation","prism_parent_response_id":self.continuation.take()}}})
            }
        };
        send(socket, &data).await
    }
    fn receive(&mut self, _: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        if let Message::Text(raw) = message {
            let v: Value = serde_json::from_str(&raw)?;
            self.acknowledge(&v, &mut events);
            self.event(&v, &mut events)?;
            self.advance();
        }
        Ok(events)
    }
}
