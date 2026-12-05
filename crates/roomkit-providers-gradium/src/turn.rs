//! Accumulate one turn until Gradium acknowledges its flush.
use crate::{GradiumSttConfig, wire::LATENCY};
use roomkit::voice::TranscriptionResult;
use serde_json::Value;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Turn {
    text: String,
    segment: Option<(f64, usize)>,
    inactive: u32,
    next_id: u64,
    pending: Option<(u64, Instant)>,
}

pub(super) enum Action {
    None,
    Words(TranscriptionResult),
    Flush(u64),
}

impl Turn {
    pub(super) fn event(
        &mut self,
        msg: &Value,
        config: &GradiumSttConfig,
        draining: bool,
    ) -> Action {
        match msg["type"].as_str() {
            Some("text") => self.words(msg),
            Some("end_text") => {
                self.segment = None;
                Action::None
            }
            Some("step" | "vad")
                if !draining && self.pending.is_none() && !self.text.is_empty() =>
            {
                self.prediction(msg, config)
            }
            Some("flushed") => self.flushed(msg["flush_id"].as_u64()),
            _ => Action::None,
        }
    }

    fn words(&mut self, msg: &Value) -> Action {
        let Some(words) = msg["text"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Action::None;
        };
        let first = self.text.is_empty();
        if first {
            tracing::debug!(target: LATENCY, "Gradium first partial transcript received");
        }
        let start = msg["start_s"].as_f64();
        if let Some((previous, offset)) = self.segment
            && start == Some(previous)
        {
            self.text.truncate(offset);
        }
        let offset = self.text.len();
        if !self.text.is_empty() {
            self.text.push(' ');
        }
        self.text.push_str(words);
        self.segment = start.map(|s| (s, offset));
        self.inactive = 0;
        Action::Words(TranscriptionResult {
            is_speech_start: first,
            is_final: false,
            ..TranscriptionResult::new(self.text.clone())
        })
    }

    fn prediction(&mut self, msg: &Value, config: &GradiumSttConfig) -> Action {
        let prob = msg["vad"]
            .as_array()
            .and_then(|horizons| {
                horizons
                    .iter()
                    .find(|h| h["horizon_s"].as_f64() == Some(2.0))
            })
            .and_then(|h| h["inactivity_prob"].as_f64());
        if !prob.is_some_and(|p| p > config.vad_threshold) {
            self.inactive = 0;
            return Action::None;
        }
        self.inactive += 1;
        if self.inactive < config.vad_steps {
            return Action::None;
        }
        self.next_id += 1;
        self.pending = Some((self.next_id, Instant::now()));
        tracing::debug!(target: LATENCY, flush_id = self.next_id, "Gradium turn decision");
        Action::Flush(self.next_id)
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    fn flushed(&mut self, id: Option<u64>) -> Action {
        let Some((expected, start)) = self.pending else {
            return Action::None;
        };
        if id != Some(expected) {
            return Action::None;
        }
        tracing::debug!(target: LATENCY, flush_id = expected, decision_to_flushed_ms = start.elapsed().as_millis(), "Gradium confirmed turn");
        self.finish().map_or(Action::None, Action::Words)
    }

    pub(super) fn finish(&mut self) -> Option<TranscriptionResult> {
        self.segment = None;
        self.inactive = 0;
        self.pending = None;
        let words = std::mem::take(&mut self.text);
        (!words.is_empty()).then(|| TranscriptionResult {
            is_speech_end: true,
            ..TranscriptionResult::new(words)
        })
    }
}
