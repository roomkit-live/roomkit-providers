//! Diagnostic reference samples at the canceller's capture rate (RFC §12.3.15).
use bytes::Bytes;
use roomkit::voice::{AudioFrame, VoiceSession};
use std::{collections::VecDeque, sync::Arc};

pub(super) type Callback = Arc<dyn Fn(Arc<VoiceSession>, &str, &AudioFrame) + Send + Sync>;

/// A stopped microphone must not retain an unbounded recording of the speaker.
#[derive(Default)]
pub(super) struct Reference {
    bytes: VecDeque<u8>,
    overrun: bool,
}

impl Reference {
    pub(super) fn feed(&mut self, frame: &AudioFrame) {
        // Always retain the current callback, even if a device uses long blocks.
        let limit = (frame.sample_rate as usize * 2).max(frame.data.len());
        if self.bytes.len() + frame.data.len() > limit {
            if !self.overrun {
                tracing::warn!(
                    discarded_samples = self.bytes.len() / 2,
                    "microphone stalled; resynchronizing diagnostic reference with current playback"
                );
            }
            self.bytes.clear();
            self.overrun = true;
        }
        self.bytes.extend(&frame.data);
    }

    pub(super) fn discard(&mut self, length: usize) {
        self.bytes.drain(..length.min(self.bytes.len()));
        self.overrun = false;
    }

    pub(super) fn take(&mut self, length: usize) -> Bytes {
        self.overrun = false;
        let mut data = Vec::with_capacity(length);
        data.extend(self.bytes.drain(..length.min(self.bytes.len())));
        data.resize(length, 0);
        data.into()
    }
}

pub(super) struct Captured {
    pub(super) pcm: Bytes,
    pub(super) taps: Option<(AudioFrame, AudioFrame)>,
}

impl From<Bytes> for Captured {
    fn from(pcm: Bytes) -> Self {
        Self { pcm, taps: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_device_block_is_kept_whole_and_playback_resumes_after_a_stall() {
        let frame = |data: &[u8]| AudioFrame {
            data: Bytes::copy_from_slice(data),
            sample_rate: 2,
            channels: 1,
            sample_width: 2,
            timestamp_ms: None,
            metadata: roomkit::model::Metadata::new(),
        };
        let mut tap = Reference::default();
        let long = frame(&[1, 0, 2, 0, 3, 0, 4, 0]);
        tap.feed(&long);
        assert_eq!(tap.take(8), long.data);
        tap.feed(&long);
        tap.feed(&frame(&[5, 0, 6, 0]));
        assert_eq!(&tap.take(4)[..], &[5, 0, 6, 0]);
        for value in 7..27 {
            let next = frame(&[value, 0, value, 0]);
            tap.feed(&next);
            assert_eq!(tap.take(4), next.data);
        }
    }
}
