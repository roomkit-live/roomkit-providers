//! Voice activity, transcriptions and audio can arrive together in one server message.
use super::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_providers_client::realtime::Event;
use roomkit_realtime::TranscriptionRole::{self, Assistant, User};
use serde_json::Value;

#[derive(Default)]
struct Speaker {
    active: bool,
    words: String,
}
impl Speaker {
    fn boundary(&mut self, role: TranscriptionRole, active: bool, events: &mut Vec<Event>) {
        if self.active != active {
            self.active = active;
            events.push(Event::Boundary(role, active));
        }
    }
    fn finish(&mut self, role: TranscriptionRole, events: &mut Vec<Event>) {
        if !self.words.is_empty() {
            events.push(Event::Transcript(
                role,
                std::mem::take(&mut self.words),
                true,
            ));
        }
    }
    fn transcript(&mut self, role: TranscriptionRole, chunk: &Value, events: &mut Vec<Event>) {
        let text = chunk
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.words.push_str(text);
        if flag(chunk, "finished") {
            self.finish(role, events);
        } else if !text.is_empty() {
            events.push(Event::Transcript(role, text.to_owned(), false));
        }
    }
}
fn flag(value: &Value, field: &str) -> bool {
    value.get(field).and_then(Value::as_bool) == Some(true)
}

#[derive(Default)]
pub(super) struct Turn {
    user: Speaker,
    assistant: Speaker,
    reasoning_in_progress: bool,
}
impl Turn {
    pub(super) fn finish_input(&mut self, events: &mut Vec<Event>) {
        self.user.finish(User, events);
        self.user.boundary(User, false, events);
    }

    pub(super) fn receive(&mut self, value: &Value, events: &mut Vec<Event>) -> Result<()> {
        let activity = value.get("voiceActivity");
        let kind = activity.and_then(|v| v.get("type").or_else(|| v.get("voiceActivityType")));
        match kind.and_then(Value::as_str) {
            Some("ACTIVITY_START") => self.user.boundary(User, true, events),
            Some("ACTIVITY_END") => self.finish_input(events),
            _ => {}
        }
        let Some(content) = value.get("serverContent") else {
            return Ok(());
        };
        if let Some(chunk) = content.get("inputTranscription") {
            self.user.transcript(User, chunk, events);
        }
        if flag(content, "interrupted") {
            self.assistant.finish(Assistant, events);
            self.user.boundary(User, true, events);
            self.assistant.boundary(Assistant, false, events);
        } else {
            self.response(content, events)?;
        }
        let status = content.get("interactionStatus").and_then(Value::as_str);
        match status {
            Some("IN_PROGRESS") => self.reasoning_in_progress = true,
            Some("IDLE") => self.reasoning_in_progress = false,
            _ => {}
        }
        if flag(content, "turnComplete") || status == Some("IDLE") {
            self.user.finish(User, events);
            self.assistant.finish(Assistant, events);
            if !self.reasoning_in_progress {
                self.assistant.boundary(Assistant, false, events);
            }
        }
        Ok(())
    }

    fn response(&mut self, content: &Value, events: &mut Vec<Event>) -> Result<()> {
        let output = content.get("outputTranscription");
        let parts = content
            .pointer("/modelTurn/parts")
            .and_then(Value::as_array);
        let audio = parts
            .into_iter()
            .flatten()
            .filter_map(|part| part.get("inlineData"))
            .filter(|blob| {
                blob.get("mimeType")
                    .and_then(Value::as_str)
                    .is_some_and(|mime| mime.split(';').next() == Some("audio/pcm"))
            });
        let mut audio = audio.peekable();
        let has_output = audio.peek().is_some()
            || output
                .and_then(|v| v.get("text"))
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty());
        if has_output && !self.assistant.active {
            self.finish_input(events);
            self.assistant.boundary(Assistant, true, events);
        }
        if let Some(chunk) = output {
            self.assistant.transcript(Assistant, chunk, events);
        }
        for blob in audio {
            let pcm = STANDARD.decode(
                blob.get("data")
                    .and_then(Value::as_str)
                    .ok_or("missing Gemini audio data")?,
            )?;
            if !pcm.len().is_multiple_of(2) {
                return Err("incomplete Gemini PCM16 sample".into());
            }
            events.push(Event::Audio(pcm.into()));
        }
        Ok(())
    }
}
