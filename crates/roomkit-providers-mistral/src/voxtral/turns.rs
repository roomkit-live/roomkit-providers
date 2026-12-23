//! A turn belongs to one WebSocket. Words can arrive after turn.end.
use super::{Result, TranscriptionResult, VoxtralSTTConfig, transcript};
use roomkit::voice::SpeakerSegment;
use serde_json::Value;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

#[derive(Default)]
enum Phase {
    #[default]
    Listening,
    Closing {
        since: Instant,
        next: Option<Next>,
        flush: bool,
    },
    Finished,
}
enum Next {
    Open,
    Ended,
}

#[derive(Default)]
pub(super) struct Turns {
    pub(super) ready: VecDeque<TranscriptionResult>,
    pub(super) deadline: Option<Instant>,
    text: String,
    speaker: Option<String>,
    phase: Phase,
    stale_flushes: u64,
    had_turn: bool,
}

fn ms(n: u32) -> Duration {
    Duration::from_millis(n.into())
}

impl Turns {
    /// Return true when the server can expedite the pending final.
    pub(super) fn feed(
        &mut self,
        cfg: &VoxtralSTTConfig,
        event: &Value,
        sending: bool,
    ) -> Result<bool> {
        let kind = event["type"].as_str().ok_or("missing Voxtral event type")?;
        if kind == "transcription.done" {
            if !cfg.diarize && !self.had_turn {
                let whole = transcript::text(event)?;
                if !whole.is_empty() {
                    self.text = whole.into();
                }
            }
            self.close(cfg);
        } else if cfg.diarize {
            if kind == "transcription.segment" {
                self.segment(cfg, event)?;
            }
        } else if kind == "transcription.text.delta" {
            let delta = transcript::text(event)?;
            if !matches!(self.phase, Phase::Finished) {
                self.partial(delta);
            }
        } else if cfg.turn_detection.is_some() {
            match kind {
                "turn.start" => self.start(cfg),
                "turn.end" => return Ok(self.end(cfg, sending)),
                "transcription.flush_done" => self.flushed(cfg),
                _ => {}
            }
        }
        Ok(false)
    }

    fn partial(&mut self, delta: &str) {
        self.text.push_str(delta);
        if !self.text.trim().is_empty() {
            let mut part = TranscriptionResult::new(self.text.trim());
            part.is_final = false;
            self.ready.push_back(part);
        }
    }

    fn start(&mut self, cfg: &VoxtralSTTConfig) {
        self.had_turn = true;
        if let Phase::Closing { since, next, .. } = &mut self.phase {
            *next = Some(Next::Open);
            // The following turn's words may arrive one model delay after turn.end.
            let cutoff = *since + Duration::from_micros(u64::from(cfg.streaming_delay_ms) * 950);
            self.deadline = Some(self.deadline.map_or(cutoff, |d| d.min(cutoff)));
        } else {
            self.phase = Phase::Listening;
        }
        let mut start = TranscriptionResult::new("");
        start.is_final = false;
        start.is_speech_start = true;
        self.ready.push_back(start);
    }

    fn end(&mut self, cfg: &VoxtralSTTConfig, sending: bool) -> bool {
        self.had_turn = true;
        if let Phase::Closing {
            next: Some(next), ..
        } = &mut self.phase
        {
            *next = Next::Ended;
        } else if matches!(self.phase, Phase::Listening) {
            let since = Instant::now();
            let wait = cfg.final_wait_ms.unwrap_or(cfg.streaming_delay_ms + 100);
            let flush = sending && wait > 0 && cfg.supports_flush();
            self.phase = Phase::Closing {
                since,
                next: None,
                flush,
            };
            self.deadline = Some(since + ms(wait));
            return flush;
        }
        false
    }

    fn flushed(&mut self, cfg: &VoxtralSTTConfig) {
        // Acknowledgements have no turn ID. Consume timed-out requests in FIFO order.
        if self.stale_flushes > 0 {
            self.stale_flushes -= 1;
        } else if let Phase::Closing { flush, .. } = &mut self.phase
            && *flush
        {
            *flush = false;
            self.close(cfg);
        }
    }

    fn segment(&mut self, cfg: &VoxtralSTTConfig, event: &Value) -> Result<()> {
        let text = transcript::text(event)?;
        let speaker = transcript::label(&event["speaker_id"])?;
        if text.trim().is_empty() {
            return Ok(());
        }
        if !self.text.is_empty() && speaker != self.speaker {
            self.close(cfg);
        }
        if self.text.is_empty() {
            self.start(cfg);
            self.speaker = speaker;
        }
        self.partial(text);
        self.deadline = Some(Instant::now() + ms(cfg.diarized_pause_ms));
        Ok(())
    }

    pub(super) fn close(&mut self, cfg: &VoxtralSTTConfig) {
        self.deadline = None;
        let text = self.text.trim();
        if !text.is_empty() {
            let mut result = TranscriptionResult::new(text);
            if cfg.diarize {
                result
                    .segments
                    .push(SpeakerSegment::new(self.speaker.take(), text));
            }
            self.ready.push_back(result);
        }
        self.text.clear();
        if let Phase::Closing { next, flush, .. } =
            std::mem::replace(&mut self.phase, Phase::Finished)
        {
            if flush {
                self.stale_flushes += 1;
            }
            if let Some(next) = next {
                self.phase = Phase::Listening;
                if matches!(next, Next::Ended) {
                    self.end(cfg, false);
                }
            }
        }
    }
}
