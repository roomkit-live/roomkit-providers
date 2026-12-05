//! Client-side timing of one streaming connection, enabled only by its trace target.
use super::audio::Pcm;
use roomkit::voice::TranscriptionResult;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const TARGET: &str = "roomkit_providers_deepgram::latency";
const HISTORY: usize = 4096;

pub(super) struct StreamTiming {
    opened: Instant,
    pcm: Pcm,
    bytes: u64,
    // Cumulative audio offset and local write completion. Audio and wall time
    // can advance at different speeds while buffered microphone data drains.
    writes: VecDeque<(Duration, Instant)>,
    last_word: Option<Duration>,
    has_words: bool,
}

impl StreamTiming {
    pub(super) fn start(pcm: Pcm) -> Option<Self> {
        // A stereo stream can interleave independent hypotheses and endpoints.
        if !tracing::enabled!(target: TARGET, tracing::Level::DEBUG) || pcm.channels != 1 {
            return None;
        }
        tracing::debug!(target: TARGET, "Deepgram connecting after first input block");
        Some(Self::new(pcm))
    }

    fn new(pcm: Pcm) -> Self {
        Self {
            opened: Instant::now(),
            pcm,
            bytes: 0,
            writes: VecDeque::new(),
            last_word: None,
            has_words: false,
        }
    }

    pub(super) fn connected(&self) {
        tracing::debug!(target: TARGET, handshake_ms = self.opened.elapsed().as_millis(), "Deepgram WebSocket ready");
    }

    pub(super) fn sent(&mut self, bytes: usize) {
        let now = Instant::now();
        if self.writes.is_empty() {
            tracing::debug!(target: TARGET, "Deepgram first audio written");
        }
        self.bytes += bytes as u64;
        let rate = u64::from(self.pcm.rate);
        let frames = self.bytes / (2 * u64::from(self.pcm.channels));
        let end = Duration::from_secs(frames / rate)
            + Duration::from_nanos(frames % rate * 1_000_000_000 / rate);
        if self.writes.len() == HISTORY {
            self.writes.pop_front();
        }
        self.writes.push_back((end, now));
    }

    pub(super) fn received(&mut self, result: &TranscriptionResult) {
        if result.is_speech_start {
            tracing::debug!(target: TARGET, "Deepgram speech start received");
        }
        if !result.text.trim().is_empty() {
            if !self.has_words {
                tracing::debug!(target: TARGET, "Deepgram first transcript received");
            }
            self.has_words = true;
            if result.is_final || result.is_speech_end {
                self.last_word = result
                    .words
                    .last()
                    .and_then(|w| Duration::try_from_secs_f64(w.get("end")?.as_f64()?).ok());
            }
        }
        if result.is_speech_end && std::mem::take(&mut self.has_words) {
            let written = self.last_word.take().and_then(|end| self.word_write(end));
            tracing::debug!(target: TARGET, last_word_write_to_endpoint_ms = written.map(|t| t.elapsed().as_millis()), "Deepgram endpoint received for speech");
        }
    }

    fn word_write(&self, end: Duration) -> Option<Instant> {
        // The oldest retained write may have displaced the word's actual block.
        if self.writes.len() == HISTORY && end < self.writes.front()?.0 {
            return None;
        }
        let index = self.writes.partition_point(|(at, _)| *at < end);
        self.writes.get(index).map(|(_, written)| *written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_burst_after_dial_is_measured_on_the_actual_write_clock() {
        let mut t = StreamTiming::new(Pcm {
            rate: 16000,
            channels: 1,
        });
        let origin = t.opened;
        for i in 1..=3 {
            t.sent(640);
            t.writes.back_mut().unwrap().1 = origin + Duration::from_millis(500 + i);
        }
        assert_eq!(
            t.word_write(Duration::from_millis(30)),
            Some(origin + Duration::from_millis(502))
        );
        assert!(t.word_write(Duration::from_millis(65)).is_none());
    }
    #[test]
    fn a_word_time_is_consumed_by_its_endpoint_and_never_reused() {
        let mut timing = StreamTiming::new(Pcm {
            rate: 16000,
            channels: 1,
        });
        let mut final_words = TranscriptionResult::new("hello");
        final_words.words =
            vec![serde_json::from_value(serde_json::json!({ "end": 1.2 })).unwrap()];
        timing.received(&final_words);
        assert_eq!(timing.last_word, Some(Duration::from_millis(1200)));
        let boundary = TranscriptionResult {
            is_speech_end: true,
            ..TranscriptionResult::new("")
        };
        timing.received(&boundary);
        assert!(timing.last_word.is_none() && !timing.has_words);
        timing.received(&boundary);
        timing.received(&TranscriptionResult::new("another turn"));
        assert!(timing.has_words && timing.last_word.is_none());
    }
}
