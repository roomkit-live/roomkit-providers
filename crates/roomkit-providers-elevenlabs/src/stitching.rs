//! Continue a played assistant turn only after its generation was read to EOF.
use roomkit::voice::{TtsContext, transcription::TranscriptionRole};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default, Debug)]
pub(super) struct History(Mutex<VecDeque<Record>>);
#[derive(Debug)]
struct Record {
    turn: String,
    voice: String,
    request: String,
    generated: Instant,
}

impl History {
    pub(super) fn apply(&self, body: &mut Value, context: &TtsContext, voice: &str) {
        let entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut turns = context
            .turns
            .iter()
            .rev()
            .filter(|t| t.role == TranscriptionRole::Assistant)
            .peekable();
        let Some(&last) = turns.peek() else { return };
        if last.interrupted
            || entries
                .iter()
                .find(|e| e.turn == last.turn_id)
                .is_some_and(|e| e.voice != voice)
        {
            return;
        }
        let mut ids = Vec::new();
        for turn in turns.take(3) {
            let Some(entry) = entries.iter().find(|e| e.turn == turn.turn_id) else {
                break;
            };
            if turn.interrupted
                || entry.voice != voice
                || entry.generated.elapsed() > Duration::from_mins(119)
            {
                break;
            }
            ids.push(&entry.request);
        }
        if ids.is_empty() {
            body["previous_text"] = json!(last.text);
        } else {
            ids.reverse();
            body["previous_request_ids"] = json!(ids);
        }
    }
    pub(super) fn commit(&self, turn: String, voice: String, request: String) {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|entry| entry.turn != turn);
        entries.push_back(Record {
            turn,
            voice,
            request,
            generated: Instant::now(),
        });
        if entries.len() > 10 {
            entries.pop_front();
        }
    }
}

pub(super) struct Pending {
    pub history: Arc<History>,
    pub turn: String,
    pub voice: String,
    pub request: String,
}
impl Pending {
    pub(super) fn finish(self) {
        self.history.commit(self.turn, self.voice, self.request);
    }
}
