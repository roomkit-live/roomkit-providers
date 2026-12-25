//! Microphone blocks to 32 ms spectra every 8 ms, and back.
//!
//! The network finishes a spectrum once it has heard `lookahead` later ones.
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use roomkit::ChannelError;
use std::{collections::VecDeque, sync::Arc};

const FFT: usize = 512;
const HOP: usize = 128;
pub(crate) const BINS: usize = FFT / 2 + 1;
/// The first window starts half a window before the first microphone sample.
const LEAD: usize = FFT / 2;

/// Samples between a microphone sample and its isolated copy.
pub(crate) const fn delay(lookahead: usize) -> usize {
    FFT + lookahead * HOP
}

pub(crate) struct Frames {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    window: Vec<f32>,
    lookahead: usize,
    /// Microphone samples a later window still needs.
    input: Vec<f32>,
    /// Spectra the network has heard but not finished.
    history: VecDeque<Vec<f32>>,
    /// Network outputs still to discard: they precede the first window.
    warmup: usize,
    /// Samples still to discard: they precede the first microphone sample.
    lead: usize,
    overlap: Vec<f32>,
    ready: VecDeque<f32>,
}

impl Frames {
    pub(crate) fn new(lookahead: usize) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        #[expect(clippy::cast_precision_loss, reason = "window indexes stay below 512")]
        let window = (0..FFT)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos())
            .collect();
        let mut frames = Self {
            forward: planner.plan_fft_forward(FFT),
            inverse: planner.plan_fft_inverse(FFT),
            window,
            lookahead,
            input: Vec::new(),
            history: VecDeque::new(),
            warmup: 0,
            lead: 0,
            overlap: Vec::new(),
            ready: VecDeque::new(),
        };
        frames.reset();
        frames
    }

    pub(crate) fn reset(&mut self) {
        self.input = vec![0.0; LEAD];
        self.history = vec![vec![0.0; BINS * 2]; self.lookahead].into();
        self.warmup = self.lookahead;
        self.lead = LEAD;
        self.overlap = vec![0.0; FFT];
        // Microphone blocks and hops rarely end together. A fixed cushion gives
        // every block its full length at one constant delay.
        self.ready = vec![0.0; delay(self.lookahead)].into();
    }

    /// Give `network` the spectra it hears and those it finishes, as interleaved
    /// real and imaginary parts, and return as much PCM as came in.
    pub(crate) fn process(
        &mut self,
        pcm: &[u8],
        network: impl FnOnce(&[f32], &[f32]) -> Result<Vec<f32>, ChannelError>,
    ) -> Result<Vec<u8>, ChannelError> {
        let samples = pcm.as_chunks::<2>().0;
        self.input.extend(
            samples
                .iter()
                .map(|&bytes| f32::from(i16::from_le_bytes(bytes)) / 32768.0),
        );
        let (heard, finishing) = self.analyze()?;
        if !heard.is_empty() {
            self.synthesize(&network(&heard, &finishing)?)?;
        }
        let mut out = Vec::with_capacity(pcm.len());
        for sample in self.ready.drain(..samples.len()) {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Clipped float audio is converted to signed PCM16 like RoomKit Python."
            )]
            let value = (sample * 32767.0).clamp(-32767.0, 32767.0) as i16;
            out.extend_from_slice(&value.to_le_bytes());
        }
        Ok(out)
    }

    fn analyze(&mut self) -> Result<(Vec<f32>, Vec<f32>), ChannelError> {
        let (mut heard, mut finishing) = (Vec::new(), Vec::new());
        let mut used = 0;
        for block in self.input.windows(FFT).step_by(HOP) {
            let mut time: Vec<_> = block.iter().zip(&self.window).map(|(x, w)| x * w).collect();
            let mut spectrum = self.forward.make_output_vec();
            self.forward.process(&mut time, &mut spectrum)?;
            let spectrum: Vec<_> = spectrum.iter().flat_map(|bin| [bin.re, bin.im]).collect();
            heard.extend_from_slice(&spectrum);
            self.history.push_back(spectrum);
            finishing.extend(self.history.pop_front().ok_or("missing spectrum")?);
            used += HOP;
        }
        self.input.drain(..used);
        Ok((heard, finishing))
    }

    fn synthesize(&mut self, isolated: &[f32]) -> Result<(), ChannelError> {
        // The transform's gain, and the sum of the squared windows at this hop.
        #[expect(clippy::cast_precision_loss, reason = "512 is exact in f32")]
        const SCALE: f32 = 1.0 / (1.5 * FFT as f32);
        for frame in isolated.as_chunks::<{ BINS * 2 }>().0 {
            if self.warmup > 0 {
                self.warmup -= 1;
                continue;
            }
            let bins = frame.as_chunks::<2>().0;
            let mut spectrum: Vec<_> = bins
                .iter()
                .map(|&[re, im]| Complex32::new(re, im))
                .collect();
            // A real signal has no phase at either end of its spectrum.
            for edge in [0, BINS - 1] {
                if let Some(bin) = spectrum.get_mut(edge) {
                    bin.im = 0.0;
                }
            }
            let mut time = self.inverse.make_output_vec();
            self.inverse.process(&mut spectrum, &mut time)?;
            for ((sum, value), weight) in self.overlap.iter_mut().zip(time).zip(&self.window) {
                *sum += value * weight * SCALE;
            }
            let discarded = self.lead.min(HOP);
            self.lead -= discarded;
            self.ready.extend(self.overlap.drain(..HOP).skip(discarded));
            self.overlap.resize(FFT, 0.0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech(samples: usize) -> Vec<i16> {
        // A repeatable sequence that never lines up with a hop.
        let mut seed = 1_u32;
        (0..samples)
            .map(|_| {
                seed = seed.wrapping_mul(48_271) % 0x7fff_ffff;
                i16::try_from(seed % 20_000).unwrap() - 10_000
            })
            .collect()
    }

    #[test]
    fn every_block_size_comes_back_whole_at_one_constant_delay() {
        let input = speech(16_000);
        let pcm: Vec<u8> = input.iter().flat_map(|s| s.to_le_bytes()).collect();
        for lookahead in [2, 6] {
            for block in [1, 127, 128, 160, 307, 320, 960, 16_000] {
                let mut frames = Frames::new(lookahead);
                let mut out = Vec::new();
                for bytes in pcm.chunks(block * 2) {
                    // A network that keeps everything it finishes.
                    let part = frames.process(bytes, |_, finishing| Ok(finishing.to_vec()));
                    let part = part.unwrap();
                    assert_eq!(part.len(), bytes.len());
                    out.extend(
                        part.as_chunks::<2>()
                            .0
                            .iter()
                            .map(|&b| i16::from_le_bytes(b)),
                    );
                }
                let delay = delay(lookahead);
                assert!(out[..delay].iter().all(|&sample| sample == 0));
                // The first 8 ms fade in: no window starts early enough to cover them whole.
                for (came, went) in out[delay..].iter().zip(&input).skip(HOP) {
                    assert!(came.abs_diff(*went) <= 2, "{lookahead} {block}");
                }
            }
        }
    }

    #[test]
    fn a_reset_forgets_the_previous_call() {
        let pcm: Vec<u8> = speech(5_000).iter().flat_map(|s| s.to_le_bytes()).collect();
        let keep = |_: &[f32], finishing: &[f32]| Ok(finishing.to_vec());
        let mut frames = Frames::new(2);
        let first = frames.process(&pcm, keep).unwrap();
        assert_ne!(frames.process(&pcm, keep).unwrap(), first);
        frames.reset();
        assert_eq!(frames.process(&pcm, keep).unwrap(), first);
    }
}
