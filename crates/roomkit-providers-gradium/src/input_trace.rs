//! Capture aggregate levels only for the opt-in latency trace.
use crate::wire::LATENCY;
use tracing::Level;

pub(super) struct InputTrace {
    rate: u32,
    samples: usize,
    peak_rms: u64,
    server_steps: usize,
}

impl InputTrace {
    pub(super) fn enabled(rate: u32) -> Option<Self> {
        tracing::enabled!(target: LATENCY, Level::DEBUG).then_some(Self {
            rate,
            samples: 0,
            peak_rms: 0,
            server_steps: 0,
        })
    }

    pub(super) fn step(&mut self) {
        self.server_steps += 1;
    }

    pub(super) fn written(&mut self, pcm: &[u8]) {
        let samples = pcm.as_chunks::<2>().0;
        if samples.is_empty() {
            return;
        }
        let energy: u64 = samples
            .iter()
            .map(|&b| u64::from(i16::from_le_bytes(b).unsigned_abs()).pow(2))
            .sum();
        self.peak_rms = self.peak_rms.max((energy / samples.len() as u64).isqrt());
        self.samples += samples.len();
        if self.samples >= self.rate as usize * 2 {
            tracing::debug!(target: LATENCY, peak_block_rms_pcm16 = self.peak_rms, server_steps = self.server_steps,
                "Gradium microphone audio sent (2 s)");
            self.samples = 0;
            self.peak_rms = 0;
            self.server_steps = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_loudest_block_and_server_steps_reset_after_two_seconds_of_audio() {
        let mut trace = InputTrace {
            rate: 8_000,
            samples: 0,
            peak_rms: 0,
            server_steps: 0,
        };
        // Four samples of equal magnitude, alternating sign.
        trace.written(&[0, 16, 0, 240, 0, 16, 0, 240]);
        trace.step();
        trace.written(&[0, 0]);
        assert_eq!(
            (trace.samples, trace.peak_rms, trace.server_steps),
            (5, 4096, 1)
        );
        trace.written(&vec![0; 2 * (16_000 - 5)]);
        assert_eq!(
            (trace.samples, trace.peak_rms, trace.server_steps),
            (0, 0, 0)
        );
    }
}
