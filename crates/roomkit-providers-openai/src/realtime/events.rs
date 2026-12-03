//! Translate server events into RoomKit callbacks and track response requests.
use super::Result;
use crate::live::callbacks::Event;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_realtime::TranscriptionRole::{Assistant, User};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Turn {
    pub(super) active: bool,
    pub(super) requested: bool,
}
impl Turn {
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
                Event::Error(
                    v.pointer("/error/code")
                        .and_then(Value::as_str)
                        .unwrap_or("error")
                        .into(),
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("OpenAI Realtime error")
                        .into(),
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(e))
    }
}
