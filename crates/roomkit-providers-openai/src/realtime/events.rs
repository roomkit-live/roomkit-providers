//! Translate server events into RoomKit callbacks and track response requests.
use super::{Result, Secrets};
use crate::live::callbacks::Event;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::Value;

pub(super) struct Turn {
    secrets: Secrets,
    pub(super) snapshots: Option<super::xai::Snapshots>,
    pub(super) active: bool,
    pub(super) requested: bool,
    pub(super) open: std::collections::BTreeSet<String>,
    pub(super) owes_response: bool,
}
impl Turn {
    pub(super) fn new(secrets: Secrets, snapshots: bool) -> Self {
        Self {
            secrets,
            snapshots: snapshots.then(super::xai::Snapshots::default),
            active: false,
            requested: false,
            open: std::collections::BTreeSet::new(),
            owes_response: false,
        }
    }

    pub(super) fn final_transcript(&mut self) -> Option<Event> {
        self.snapshots.as_mut()?.finish()
    }

    pub(super) fn cancel_tools(&mut self) -> Option<Event> {
        self.owes_response = false;
        let ids = std::mem::take(&mut self.open);
        (!ids.is_empty()).then(|| Event::Cancelled(ids.into_iter().collect()))
    }

    fn error(&self, code: &str, message: &str) -> Event {
        Event::Error(
            self.secrets.clean(code, 96),
            self.secrets.clean(message, 512),
        )
    }

    pub(super) fn event(&mut self, v: &Value) -> Result<Option<Event>> {
        let field = |key: &str| {
            v.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let e = match v.get("type").and_then(Value::as_str).unwrap_or_default() {
            "response.created" => {
                self.active = true;
                self.requested = false;
                Event::Boundary(Assistant, true)
            }
            "response.done" => {
                self.active = false;
                self.requested = false;
                Event::Boundary(Assistant, false)
            }
            "response.output_item.done" => {
                let Some(item) = v
                    .get("item")
                    .filter(|i| i.get("type").is_some_and(|t| t == "function_call"))
                else {
                    return Ok(None);
                };
                let Some(id) = item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(None);
                };
                if !self.open.insert(id.into()) {
                    return Ok(None);
                }
                self.owes_response = true;
                let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
                Event::Tool(
                    id.into(),
                    name.into(),
                    roomkit_providers_client::realtime::function_arguments(item),
                )
            }
            "input_audio_buffer.speech_started" => Event::Boundary(User, true),
            "input_audio_buffer.speech_stopped" => Event::Boundary(User, false),
            "response.output_audio.delta" => Event::Audio(STANDARD.decode(field("delta"))?.into()),
            "response.output_audio_transcript.delta" | "response.output_text.delta" => {
                Event::Transcript(Assistant, field("delta"), false)
            }
            "response.output_audio_transcript.done" => {
                Event::Transcript(Assistant, field("transcript"), true)
            }
            "response.output_text.done" => Event::Transcript(Assistant, field("text"), true),
            "conversation.item.input_audio_transcription.completed" => {
                Event::Transcript(User, field("transcript"), true)
            }
            "error" => {
                self.requested = false;
                self.error(
                    v.pointer("/error/code")
                        .and_then(Value::as_str)
                        .unwrap_or("error"),
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("OpenAI Realtime error"),
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(e))
    }

    /// A failed response reports an error before the response-end callback.
    pub(super) fn response_error(&self, v: &Value) -> Option<Event> {
        if v.get("type")?.as_str()? != "response.done"
            || v.pointer("/response/status")?.as_str()? != "failed"
        {
            return None;
        }
        let code = v
            .pointer("/response/status_details/error/code")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                v.pointer("/response/status_details/error/type")
                    .and_then(Value::as_str)
            })
            .unwrap_or("unknown");
        let message = v
            .pointer("/response/status_details/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Unknown error");
        Some(self.error(code, message))
    }
}
