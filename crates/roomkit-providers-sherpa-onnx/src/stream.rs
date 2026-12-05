use crate::denoiser::model::Model;
use roomkit::ChannelError;
use sherpa_onnx::OnlineSpeechDenoiser;
use std::collections::VecDeque;

pub(super) const RATE: u32 = 16_000;
const QUIET_TAIL: usize = 1600; // 100 ms; let the delayed tail of speech reach the VAD.
const QUIET_RMS: f64 = 0.005;

pub(super) struct Stream {
    native: OnlineSpeechDenoiser,
    pending: VecDeque<f32>,
    initial_padding: usize,
    quiet_samples: Option<usize>,
}

impl Stream {
    pub(super) fn load(model: &Model) -> Result<Self, ChannelError> {
        let native = model.open()?;
        // The 512-sample FFT in the VoxLock export can withhold up to 511 samples
        // depending on the microphone block size. A fixed cushion keeps both
        // voices and pauses on the same clock across automatic enrollment.
        let (hop, initial_padding, quiet_samples) = match model {
            Model::DpdfNet2(_) => (160, 160, Some(QUIET_TAIL)),
            Model::VoxLock { .. } => (128, 512, None),
        };
        if native.sample_rate() != 16_000 || native.frame_shift_in_samples() != hop {
            return Err(format!("unexpected sample rate or hop for {}", model.name()).into());
        }
        Ok(Self {
            native,
            pending: VecDeque::from(vec![0.0; initial_padding]),
            initial_padding,
            quiet_samples,
        })
    }

    pub(super) fn reset(&mut self) {
        self.native.reset();
        self.pending.clear();
        self.pending.resize(self.initial_padding, 0.0);
        if let Some(quiet) = &mut self.quiet_samples {
            *quiet = QUIET_TAIL;
        }
    }

    fn active_samples(&mut self, samples: &[f32], count: i32) -> usize {
        let Some(quiet) = &mut self.quiet_samples else {
            // VoxLock uses the noise floor for enrollment and tracks overlapping speakers.
            return samples.len();
        };
        let energy: f64 = samples.iter().map(|&v| f64::from(v).powi(2)).sum();
        if energy < QUIET_RMS.powi(2) * f64::from(count) {
            let tail = QUIET_TAIL.saturating_sub(*quiet);
            *quiet = quiet.saturating_add(samples.len());
            samples.len().min(tail)
        } else {
            *quiet = 0;
            samples.len()
        }
    }

    pub(super) fn process(&mut self, pcm: &[u8]) -> Result<Vec<u8>, ChannelError> {
        let samples: Vec<_> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.0)
            .collect();
        let count = i32::try_from(samples.len())?;
        let active = self.active_samples(&samples, count);
        if active == 0 {
            return Ok(vec![0; pcm.len()]);
        }
        let input = samples
            .get(..active)
            .ok_or("invalid denoiser tail length")?;
        self.pending.extend(self.native.run(input, 16_000).samples);
        let mut out = Vec::with_capacity(pcm.len());
        // Non-hop-aligned frames can leave a partial hop inside the engine.
        out.resize(active.saturating_sub(self.pending.len()) * 2, 0);
        for sample in self.pending.drain(..active.min(self.pending.len())) {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Clipped float audio is converted to signed PCM16 like RoomKit Python."
            )]
            let value = (sample * 32767.0).clamp(-32767.0, 32767.0) as i16;
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.resize(pcm.len(), 0);
        Ok(out)
    }
}
