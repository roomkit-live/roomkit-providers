//! Give a recognizer the microphone at its own rate.
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AudioFrame, pipeline::PcmRateConverter},
};

/// Rate of the samples given to a recognizer.
const RATE: u32 = 16_000;

/// Converts one microphone stream, mono or stereo PCM16 at any rate, to mono samples
/// at 16 kHz.
#[derive(Debug)]
pub struct WakeAudio {
    source_rate: u32,
    rate: PcmRateConverter,
    samples: u64,
}

impl WakeAudio {
    /// Convert a stream that begins at this rate.
    ///
    /// # Errors
    /// The rate cannot be converted.
    pub fn new(source_rate: u32) -> Result<Self, ChannelError> {
        Ok(Self {
            source_rate,
            rate: PcmRateConverter::new(source_rate, RATE)?,
            samples: 0,
        })
    }

    /// Refuse a frame no recognizer can read.
    ///
    /// # Errors
    /// The frame is not mono or stereo PCM16.
    pub fn check(frame: &AudioFrame) -> Result<(), ChannelError> {
        let sample = usize::from(frame.channels) * 2;
        if frame.sample_width != 2
            || !matches!(frame.channels, 1 | 2)
            || !frame.data.len().is_multiple_of(sample)
        {
            return Err("the wake word detector requires mono or stereo PCM16".into());
        }
        Ok(())
    }

    /// The samples of the next frame, between -1 and 1.
    ///
    /// # Errors
    /// The rate of the stream changed, or the frame cannot be converted.
    pub fn push(&mut self, frame: &AudioFrame) -> Result<Vec<f32>, ChannelError> {
        Self::check(frame)?;
        if frame.sample_rate != self.source_rate {
            return Err("the microphone rate changed during a wake word stream".into());
        }
        let samples: Vec<_> = self
            .rate
            .push(mono(frame))?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
            .collect();
        self.samples += samples.len() as u64;
        Ok(samples)
    }

    /// Length of the stream so far, in seconds.
    #[expect(
        clippy::cast_precision_loss,
        reason = "centuries of samples stay exact in a double"
    )]
    pub fn seconds(&self) -> f64 {
        self.samples as f64 / f64::from(RATE)
    }
}

fn mono(frame: &AudioFrame) -> Bytes {
    if frame.channels == 1 {
        return frame.data.clone();
    }
    frame
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[a, b, c, d]| {
            i16::midpoint(i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])).to_le_bytes()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::voice::AudioFrameOptions;

    fn frame(data: Vec<u8>, sample_rate: u32, channels: u16) -> AudioFrame {
        let options = AudioFrameOptions {
            sample_rate,
            channels,
            ..Default::default()
        };
        AudioFrame::new(data.into(), options).unwrap()
    }

    #[test]
    fn stereo_is_averaged_and_the_clock_follows_the_samples() {
        let mut audio = WakeAudio::new(16_000).unwrap();
        let stereo: Vec<u8> = [16_384_i16, 0]
            .repeat(1_600)
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let samples = audio.push(&frame(stereo, 16_000, 2)).unwrap();
        assert_eq!(samples.len(), 1_600);
        assert!(samples.iter().all(|s| (s - 0.25).abs() < 1e-3));
        assert!((audio.seconds() - 0.1).abs() < 1e-9);
    }

    #[test]
    fn the_rate_of_a_stream_does_not_change() {
        let mut audio = WakeAudio::new(16_000).unwrap();
        assert!(audio.push(&frame(vec![0; 960], 48_000, 1)).is_err());
    }
}
