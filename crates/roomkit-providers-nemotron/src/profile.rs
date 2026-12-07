//! Summarize coactivity using scores from the same 10 ms prediction frame.
use super::{ACTIVE_THRESHOLD, FRAME_SAMPLES};
use parakeet_rs::sortformer::RawDiarizationPredictions;

const TARGET: &str = "roomkit_providers_nemotron::activity";
const SAMPLES_PER_MS: u64 = 16;

#[derive(Default)]
struct Window {
    peak: Option<(usize, [(char, f32); 2])>,
    overlap_samples: usize,
}

impl Window {
    fn observe(&mut self, offset: usize, samples: usize, scores: impl Iterator<Item = f32>) {
        let mut first = ('?', -1.0);
        let mut second = ('?', -1.0);
        for candidate in ('A'..='H').zip(scores) {
            if candidate.1 > first.1 {
                second = first;
                first = candidate;
            } else if candidate.1 > second.1 {
                second = candidate;
            }
        }
        if first.1 < ACTIVE_THRESHOLD || second.1 < 0.0 {
            return;
        }
        if second.1 >= ACTIVE_THRESHOLD {
            self.overlap_samples += samples;
        }
        if self.peak.is_none_or(|(_, [_, prior])| second.1 > prior.1) {
            self.peak = Some((offset, [first, second]));
        }
    }
}

pub(super) fn report(output: &RawDiarizationPredictions, start: u64, samples: usize) {
    if !tracing::enabled!(target: TARGET, tracing::Level::DEBUG) {
        return;
    }
    let mut window = Window::default();
    for (offset, row) in (0..samples).step_by(FRAME_SAMPLES).zip(
        output
            .predictions
            .outer_iter()
            .take(output.num_valid_frames),
    ) {
        window.observe(
            offset,
            (samples - offset).min(FRAME_SAMPLES),
            row.iter().copied(),
        );
    }
    if let Some((offset, [(a, pa), (b, pb)])) = window.peak {
        tracing::debug!(target: TARGET, window_start_ms = start / SAMPLES_PER_MS,
            window_end_ms = (start + samples as u64) / SAMPLES_PER_MS,
            frame_ms = (start + offset as u64) / SAMPLES_PER_MS,
            overlap_ms = window.overlap_samples as u64 / SAMPLES_PER_MS,
            "Nemotron activity | {a}={pa:.3} {b}={pb:.3}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternating_speakers_do_not_overlap() {
        let mut window = Window::default();
        window.observe(0, 160, [0.1, 0.3, 0.2].into_iter());
        assert!(window.peak.is_none());
        window.observe(160, 160, [0.99, 0.1, 0.2].into_iter());
        window.observe(320, 160, [0.12, 0.3, 0.98].into_iter());
        assert_eq!(window.overlap_samples, 0);
        assert_eq!(window.peak, Some((320, [('C', 0.98), ('B', 0.3)])));
    }

    #[test]
    fn overlap_counts_only_real_samples_and_keeps_a_simultaneous_pair() {
        let mut window = Window::default();
        window.observe(0, 160, [0.99, 0.5, 0.2].into_iter());
        window.observe(160, 56, [0.02, 0.72, 0.85].into_iter());
        assert_eq!(window.overlap_samples, 216);
        assert_eq!(window.peak, Some((160, [('C', 0.85), ('B', 0.72)])));
    }
}
