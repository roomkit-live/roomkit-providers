//! Locate sound in the mono PCM16 input, on the same sample clock as Deepgram.
use std::{fmt, time::Duration};

// A full-scale PCM16 amplitude of 32768 gives about 328 at -40 dBFS.
const MIN_RMS: u64 = 328;

#[derive(Default)]
pub(super) struct InputLevel {
    rate: u32,
    frames: u64,
    listening_from: u64,
    block_start: u64,
    energy: u64,
    first: Option<u64>,
    last: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SoundTiming {
    first_from_listening_ms: i128,
    first_to_last: Duration,
    last_to_endpoint: Duration,
}

impl fmt::Display for SoundTiming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "first sound {:+} ms from listening | first to last sound {} ms | last sound to endpoint {} ms",
            self.first_from_listening_ms,
            self.first_to_last.as_millis(),
            self.last_to_endpoint.as_millis()
        )
    }
}

impl InputLevel {
    pub(super) fn listening(&mut self) {
        self.finish_block();
        self.listening_from = self.frames;
    }

    pub(super) fn push(&mut self, pcm: &[u8], rate: u32) {
        self.rate = rate;
        let size = u64::from(rate.div_ceil(100));
        for &bytes in pcm.as_chunks::<2>().0 {
            let value = u64::from(i16::from_le_bytes(bytes).unsigned_abs());
            self.energy += value * value;
            self.frames += 1;
            if self.frames - self.block_start == size {
                self.finish_block();
            }
        }
    }

    pub(super) fn endpoint(&mut self) -> (Duration, Option<SoundTiming>) {
        self.finish_block();
        let sound = self.first.take().map(|first| SoundTiming {
            first_from_listening_ms: i128::from(self.ms(first))
                - i128::from(self.ms(self.listening_from)),
            first_to_last: Duration::from_millis(self.ms(self.last - first)),
            last_to_endpoint: Duration::from_millis(self.ms(self.frames - self.last)),
        });
        (Duration::from_millis(self.ms(self.frames)), sound)
    }

    fn finish_block(&mut self) {
        let count = self.frames - self.block_start;
        if count > 0 && self.energy >= MIN_RMS * MIN_RMS * count {
            self.first.get_or_insert(self.block_start);
            self.last = self.frames;
        }
        self.block_start = self.frames;
        self.energy = 0;
    }

    fn ms(&self, frames: u64) -> u64 {
        (frames * 1000)
            .checked_div(u64::from(self.rate))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(meter: &mut InputLevel, rate: u32, frames: u32, level: i16) {
        let pcm: Vec<_> = (0..frames).flat_map(|_| level.to_le_bytes()).collect();
        for chunk in pcm.chunks(74) {
            meter.push(chunk, rate);
        }
    }

    #[test]
    fn waiting_before_sound_only_changes_the_first_offset() {
        for rate in [16000, 44100, 48000] {
            for wait in [1, 4] {
                let mut meter = InputLevel::default();
                meter.listening();
                feed(&mut meter, rate, wait * rate, 50);
                feed(&mut meter, rate, rate / 2, -500);
                feed(&mut meter, rate, rate * 6 / 10, 0);
                let (fed, sound) = meter.endpoint();
                assert_eq!(fed, Duration::from_millis(u64::from(wait) * 1000 + 1100));
                assert_eq!(
                    sound,
                    Some(SoundTiming {
                        first_from_listening_ms: i128::from(wait) * 1000,
                        first_to_last: Duration::from_millis(500),
                        last_to_endpoint: Duration::from_millis(600),
                    })
                );
            }
        }
    }

    #[test]
    fn sound_after_listening_cannot_start_in_the_preceding_quiet_block() {
        let mut meter = InputLevel::default();
        feed(&mut meter, 16000, 128, 0);
        meter.listening();
        feed(&mut meter, 16000, 32, 2000);
        let sound = meter.endpoint().1.unwrap();
        assert_eq!(sound.first_from_listening_ms, 0);
        assert_eq!(sound.first_to_last, Duration::from_millis(2));
    }

    #[test]
    fn an_endpoint_resets_activity_and_overlapping_sound_predates_listening() {
        let mut meter = InputLevel::default();
        feed(&mut meter, 16000, 160, 900);
        assert!(meter.endpoint().1.is_some());
        feed(&mut meter, 16000, 320, 0);
        assert!(meter.endpoint().1.is_none());
        feed(&mut meter, 16000, 480, 800);
        meter.listening();
        feed(&mut meter, 16000, 80, 800);
        assert_eq!(
            meter.endpoint().1,
            Some(SoundTiming {
                first_from_listening_ms: -30,
                first_to_last: Duration::from_millis(35),
                last_to_endpoint: Duration::from_millis(0),
            })
        );
    }
}
