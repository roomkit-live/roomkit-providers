//! Prebuffer and drain one session within the shared physical speaker capacity.
use std::collections::VecDeque;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Playback {
    Priming,
    Draining,
    Interrupted,
}

pub(super) struct Speaker {
    samples: VecDeque<i16>,
    limit: usize,
    prebuffer: usize,
    idle_limit: usize,
    idle_samples: usize,
    phase: Playback,
    complete: bool,
    pub(super) playing: bool,
    pub(super) stream: Option<super::stream::Owner>,
    pub(super) underruns: u64,
    pub(super) rendered_samples: u64,
}

pub(super) struct Played {
    pub(super) written: usize,
    pub(super) ended: bool,
}

impl Speaker {
    pub(super) fn new(rate: u32, prebuffer: Duration) -> Self {
        let per_second = usize::try_from(rate).unwrap_or(usize::MAX / 30);
        let prime = prebuffer.as_millis() * u128::from(rate) / 1000;
        Self {
            samples: VecDeque::new(),
            limit: per_second * usize::try_from(super::options::QUEUE_SECONDS).unwrap_or(30),
            prebuffer: usize::try_from(prime).unwrap_or(usize::MAX).max(1),
            idle_limit: (per_second / 10).max(1),
            idle_samples: 0,
            phase: Playback::Priming,
            complete: false,
            playing: false,
            stream: None,
            underruns: 0,
            rendered_samples: 0,
        }
    }

    pub(super) fn buffered(&self) -> usize {
        self.samples.len()
    }
    pub(super) fn pending(&self) -> bool {
        self.playing || self.complete
    }
    /// Returns the number of bytes excluded by the shared queue capacity or sample alignment.
    pub(super) fn append(&mut self, bytes: &[u8], reserved: usize) -> usize {
        if bytes.is_empty() {
            return 0;
        }
        let available = self
            .limit
            .saturating_sub(self.samples.len())
            .saturating_sub(reserved);
        let samples = bytes.as_chunks::<2>().0.iter().copied().take(available);
        let accepted = samples.len() * 2;
        if accepted == 0 {
            return bytes.len();
        }
        self.samples.extend(samples.map(i16::from_le_bytes));
        self.playing = true;
        if self.phase == Playback::Interrupted {
            self.phase = Playback::Priming;
        }
        self.complete = false;
        self.idle_samples = 0;
        bytes.len() - accepted
    }

    pub(super) fn end(&mut self) {
        if self.phase != Playback::Interrupted {
            self.complete = true;
        }
    }

    pub(super) fn interrupt(&mut self) {
        self.stream.take();
        self.samples.clear();
        self.idle_samples = 0;
        self.phase = Playback::Interrupted;
        self.complete = false;
        self.playing = false;
    }

    /// CPAL can vary its callback size. Count elapsed samples for the 100 ms idle release.
    pub(super) fn render(&mut self, output: &mut [i16]) -> Played {
        let mut played = Played {
            written: 0,
            ended: false,
        };
        output.fill(0);
        if self.phase == Playback::Interrupted || output.is_empty() {
            return played;
        }
        if self.phase == Playback::Priming {
            if self.samples.is_empty() {
                played.ended = std::mem::take(&mut self.complete);
                self.playing = false;
                return played;
            }
            if self.samples.len() < self.prebuffer
                && !self.complete
                && self.idle_samples < self.idle_limit
            {
                self.idle_samples = self.idle_samples.saturating_add(output.len());
                return played;
            }
            self.phase = Playback::Draining;
        }
        played.written = output.len().min(self.samples.len());
        self.rendered_samples = self.rendered_samples.saturating_add(played.written as u64);
        for (dest, sample) in output.iter_mut().zip(self.samples.drain(..played.written)) {
            *dest = sample;
        }
        if played.written < output.len() {
            self.phase = Playback::Priming;
            self.idle_samples = 0;
            played.ended = std::mem::take(&mut self.complete);
            if !played.ended {
                self.underruns += 1;
            }
        }
        self.playing = played.written != 0 || !self.samples.is_empty();
        played
    }
}

#[cfg(test)]
#[path = "speaker_tests.rs"]
mod tests;
