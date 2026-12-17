//! Each transcript has its own lifetime. A listener cue can overlap a sentence.
use roomkit_providers_client::realtime::Event;
use roomkit_realtime::TranscriptionRole::{self, Assistant, User};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Transcripts {
    active: BTreeMap<String, (TranscriptionRole, String)>,
    preview: Option<String>,
}

impl Transcripts {
    pub(super) fn receive(&mut self, kind: &str, value: &Value, events: &mut Vec<Event>) {
        let Some(id) = value.get("transcript_id").and_then(Value::as_str) else {
            return;
        };
        match kind {
            "output.transcript.start" => {
                let role = match value.get("source").and_then(Value::as_str) {
                    Some("user") => User,
                    Some("model") => Assistant,
                    _ => return,
                };
                if !self.active.values().any(|(speaker, _)| *speaker == role) {
                    events.push(Event::Boundary(role, true));
                }
                self.active
                    .entry(id.into())
                    .or_insert_with(|| (role, String::new()));
            }
            "output.transcript.delta" => {
                let Some((role, words)) = self.active.get_mut(id) else {
                    return;
                };
                let Some(text) = value.get("text").and_then(Value::as_str) else {
                    return;
                };
                match value.get("transcription_type").and_then(Value::as_str) {
                    Some("interim") if *role == User => {
                        self.preview = (!text.is_empty()).then(|| id.to_owned());
                        let preview = if text.is_empty() {
                            String::new()
                        } else {
                            format!("{words}{text}")
                        };
                        events.push(Event::InputPreview(preview));
                    }
                    Some("final") | None if !text.is_empty() => {
                        if self.preview.as_deref() == Some(id) {
                            self.preview = None;
                            events.push(Event::InputPreview(String::new()));
                        }
                        words.push_str(text);
                        events.push(Event::Transcript(*role, text.into(), false));
                    }
                    _ => {}
                }
            }
            "output.transcript.stop" => self.stop(id, events),
            _ => {}
        }
    }

    fn stop(&mut self, id: &str, events: &mut Vec<Event>) {
        let Some((role, text)) = self.active.remove(id) else {
            return;
        };
        if self.preview.as_deref() == Some(id) {
            self.preview = None;
            events.push(Event::InputPreview(String::new()));
        }
        if !text.trim().is_empty() {
            events.push(Event::Transcript(role, text, true));
        }
        if !self.active.values().any(|(speaker, _)| *speaker == role) {
            events.push(Event::Boundary(role, false));
        }
    }

    pub(super) fn finish(&mut self, events: &mut Vec<Event>) {
        while let Some(id) = self.active.keys().next().cloned() {
            self.stop(&id, events);
        }
    }
}
