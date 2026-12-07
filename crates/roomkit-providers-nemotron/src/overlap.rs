//! Concurrent speakers on the input audio clock. Each bit is one model slot.
use super::ACTIVE_THRESHOLD;

const TARGET: &str = "roomkit_providers_nemotron::overlap";

pub(super) fn enabled() -> bool {
    tracing::enabled!(target: TARGET, tracing::Level::DEBUG)
}

#[derive(Default)]
pub(super) struct Overlap {
    mask: u8,
    start: u64,
    end: u64,
}

fn concurrent(scores: impl Iterator<Item = f32>) -> u8 {
    let mask = (0..8).zip(scores).fold(0u8, |bits, (i, score)| {
        if score >= ACTIVE_THRESHOLD {
            bits | (1 << i)
        } else {
            bits
        }
    });
    if mask.count_ones() >= 2 { mask } else { 0 }
}

fn labels(mask: u8) -> String {
    ('A'..='H')
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, label)| label.to_string())
        .collect::<Vec<_>>()
        .join(" + ")
}

impl Overlap {
    pub(super) fn observe(&mut self, scores: impl Iterator<Item = f32>, start: u64, end: u64) {
        let mask = concurrent(scores);
        if mask != self.mask || start != self.end {
            self.finish();
            if mask != 0 {
                self.mask = mask;
                self.start = start;
                tracing::debug!(target: TARGET, "Mixed voices {} from {} ms", labels(mask), start / 16);
            }
        }
        self.end = end;
    }

    pub(super) fn finish(&mut self) {
        let mask = std::mem::take(&mut self.mask);
        if mask != 0 {
            tracing::debug!(target: TARGET, "Mixed voices {} ended at {} ms ({} ms together)",
                labels(mask), self.end / 16, (self.end - self.start) / 16);
        }
    }
}

impl Drop for Overlap {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lists_every_simultaneous_speaker_and_ignores_single_voices() {
        assert_eq!(concurrent([0.99, 0.01].into_iter()), 0);
        assert_eq!(concurrent([0.02, 0.97].into_iter()), 0);
        assert_eq!(
            labels(concurrent([0.7, 0.49, 0.5, 0.9].into_iter())),
            "A + C + D"
        );
    }

    #[test]
    fn a_span_continues_across_windows_and_ends_on_a_solo_frame() {
        let mut overlap = Overlap::default();
        overlap.observe([0.6, 0.8].into_iter(), 10_080, 10_240);
        overlap.observe([0.8, 0.7].into_iter(), 10_240, 10_400);
        assert_eq!(
            (overlap.mask, overlap.start, overlap.end),
            (3, 10_080, 10_400)
        );
        overlap.observe([0.2, 0.6].into_iter(), 10_400, 10_560);
        assert_eq!(overlap.mask, 0);
        overlap.observe([0.2, 0.7, 0.8].into_iter(), 10_560, 10_602);
        assert_eq!(
            (overlap.mask, overlap.start, overlap.end),
            (6, 10_560, 10_602)
        );
        overlap.finish();
        assert_eq!(overlap.mask, 0);
    }
}
