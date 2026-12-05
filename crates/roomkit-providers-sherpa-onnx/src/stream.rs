use roomkit::ChannelError;
use sherpa_onnx::{OnlineSpeechDenoiser, OnlineSpeechDenoiserConfig};
use std::collections::VecDeque;

pub(super) const RATE: u32 = 16_000;
const QUIET_TAIL: usize = 1600; // 100 ms; let the delayed tail of speech reach the VAD.
const QUIET_RMS: f64 = 0.005;

pub(super) struct Stream {
    native: OnlineSpeechDenoiser,
    pending: VecDeque<f32>,
    hop: usize,
    quiet_samples: usize,
}

impl Stream {
    pub(super) fn load(model: &str) -> Result<Self, ChannelError> {
        let mut config = OnlineSpeechDenoiserConfig::default();
        config.model.dpdfnet.model = Some(model.to_owned());
        let native = OnlineSpeechDenoiser::create(&config).ok_or("could not load DPDFNet2")?;
        let hop = usize::try_from(native.frame_shift_in_samples())?;
        if native.sample_rate() != 16_000 || hop != 160 {
            return Err("expected the 16 kHz DPDFNet2 model with a 10 ms hop".into());
        }
        Ok(Self {
            native,
            pending: VecDeque::from(vec![0.0; hop]),
            hop,
            quiet_samples: QUIET_TAIL,
        })
    }

    pub(super) fn reset(&mut self) {
        self.native.reset();
        self.pending.clear();
        self.pending.resize(self.hop, 0.0);
        self.quiet_samples = QUIET_TAIL;
    }

    pub(super) fn process(&mut self, pcm: &[u8]) -> Result<Vec<u8>, ChannelError> {
        let samples: Vec<_> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.0)
            .collect();
        let count = i32::try_from(samples.len())?;
        let energy: f64 = samples.iter().map(|&v| f64::from(v).powi(2)).sum();
        let active = if energy < QUIET_RMS.powi(2) * f64::from(count) {
            let tail = QUIET_TAIL.saturating_sub(self.quiet_samples);
            self.quiet_samples = self.quiet_samples.saturating_add(samples.len());
            samples.len().min(tail)
        } else {
            self.quiet_samples = 0;
            samples.len()
        };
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
