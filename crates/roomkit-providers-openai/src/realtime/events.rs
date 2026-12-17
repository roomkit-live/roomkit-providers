//! Translate server events into RoomKit callbacks and track response requests.
use super::{Result, Secrets};
use crate::live::callbacks::Event;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::Value;

pub(super) struct Turn {
    secrets: Secrets,
    pub(super) active: bool,
    pub(super) requested: bool,
}
impl Turn {
    pub(super) fn new(secrets: Secrets) -> Self {
        Self {
            secrets,
            active: false,
            requested: false,
        }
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
