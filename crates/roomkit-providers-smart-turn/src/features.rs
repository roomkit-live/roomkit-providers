//! Whisper Tiny's normalized log-mel input: 80 bands, 800 centered frames.
use realfft::{RealFftPlanner, RealToComplex};
use roomkit::ChannelError;
use std::{f64::consts::TAU, sync::Arc};

const N: usize = 400;
const HOP: usize = 160;
const FRAMES: usize = 800;
const SAMPLES: usize = FRAMES * HOP;
const BANDS: usize = 80;

pub(super) struct Features {
    fft: Arc<dyn RealToComplex<f32>>,
    hann: Vec<f32>,
    filters: Vec<Vec<(usize, f32)>>,
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "FFT indices and bounded mel weights fit single precision"
)]
impl Features {
    pub(super) fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(N);
        let hann = (0..N)
            .map(|i| (0.5 - 0.5 * (TAU * i as f64 / N as f64).cos()) as f32)
            .collect();
        let logstep = 6.4_f64.ln() / 27.0;
        let max_mel = 15.0 + 8.0_f64.ln() / logstep;
        let edges: Vec<_> = (0..BANDS + 2)
            .map(|i| {
                let mel = max_mel * i as f64 / (BANDS + 1) as f64;
                if mel < 15.0 {
                    mel * 200.0 / 3.0
                } else {
                    1000.0 * ((mel - 15.0) * logstep).exp()
                }
            })
            .collect();
        let filters = edges
            .array_windows::<3>()
            .map(|&[a, b, c]| {
                (0..=N / 2)
                    .filter_map(|k| {
                        let hz = k as f64 * 40.0;
                        let w = ((hz - a) / (b - a)).min((c - hz) / (c - b));
                        (w > 0.0).then_some((k, (w * 2.0 / (c - a)) as f32))
                    })
                    .collect()
            })
            .collect();
        Self { fft, hann, filters }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "FFT frames, reflected sample indices and mel bins are bounded by fixed model dimensions"
    )]
    pub(super) fn extract(&self, pcm: &[u8], rate: u32) -> Result<Vec<f32>, ChannelError> {
        let samples = window(pcm, rate)?;
        let mut time = self.fft.make_input_vec();
        let mut spectrum = self.fft.make_output_vec();
        let mut scratch = self.fft.make_scratch_vec();
        let mut powers = [0.0; N / 2 + 1];
        let mut features = vec![0.0; BANDS * FRAMES];
        let mut peak = f32::NEG_INFINITY;
        for t in 0..FRAMES {
            let center = t * HOP;
            for (j, slot) in time.iter_mut().enumerate() {
                // Reflect padding at the edges, as in Whisper's centered STFT.
                let idx = (center + j).abs_diff(N / 2);
                let idx = if idx < SAMPLES {
                    idx
                } else {
                    2 * SAMPLES - 2 - idx
                };
                *slot = samples[idx] * self.hann[j];
            }
            self.fft
                .process_with_scratch(&mut time, &mut spectrum, &mut scratch)?;
            for (p, z) in powers.iter_mut().zip(&spectrum) {
                *p = z.norm_sqr();
            }
            for (band, filter) in self.filters.iter().enumerate() {
                let energy: f32 = filter.iter().map(|&(k, w)| powers[k] * w).sum();
                let value = energy.max(1e-10).log10();
                features[band * FRAMES + t] = value;
                peak = peak.max(value);
            }
        }
        for x in &mut features {
            *x = ((*x).max(peak - 8.0) + 4.0) / 4.0;
        }
        Ok(features)
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Normalize PCM samples with a double precision accumulator"
)]
fn window(pcm: &[u8], rate: u32) -> Result<Vec<f32>, ChannelError> {
    let (input, tail) = pcm.as_chunks::<2>();
    if rate == 0 || !tail.is_empty() {
        return Err("Smart Turn requires aligned mono PCM16 and a positive sample rate".into());
    }
    let length = u128::try_from(input.len())?;
    let count = length * 16_000 / u128::from(rate);
    let keep = usize::try_from(count.min(SAMPLES as u128))?;
    let mut out = vec![0.0; SAMPLES];
    // Iterate only the trailing model window, even for high-rate or long inputs.
    let tail = out.iter_mut().skip(SAMPLES - keep);
    for (index, slot) in (count - keep as u128..count).zip(tail) {
        let source = if rate == 16_000 {
            index
        } else {
            index
                .checked_mul(length.saturating_sub(1))
                .ok_or("PCM duration overflow")?
                / count.saturating_sub(1).max(1)
        };
        let sample = input
            .get(usize::try_from(source)?)
            .ok_or("invalid PCM index")?;
        *slot = f32::from(i16::from_le_bytes(*sample)) / 32768.0;
    }
    let mean = out.iter().map(|&v| f64::from(v)).sum::<f64>() / SAMPLES as f64;
    let variance = out
        .iter()
        .map(|&v| (f64::from(v) - mean).powi(2))
        .sum::<f64>()
        / SAMPLES as f64;
    let inv = 1.0 / (variance + 1e-7).sqrt();
    for v in &mut out {
        *v = ((f64::from(*v) - mean) * inv) as f32;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_mel_matches_the_normalized_whisper_reference() -> Result<(), ChannelError> {
        let pcm: Vec<_> = (0..23_000)
            .flat_map(|i| {
                i16::try_from((i * 1297) % 30_011 - 15_005)
                    .unwrap()
                    .to_le_bytes()
            })
            .collect();
        let features = Features::new().extract(&pcm, 16_000)?;
        for (band, frame, expected) in [
            (0, 60, -0.226_400_5),
            (0, 680, 0.730_067_25),
            (3, 700, 1.012_285_2),
            (7, 755, 0.922_511),
            (20, 770, 1.186_663_4),
            (51, 780, 1.062_324),
            (79, 799, 1.163_636_7),
        ] {
            let value = features.get(band * FRAMES + frame).unwrap();
            assert!((value - expected).abs() < 2e-5, "{band}/{frame}: {value}");
        }
        Ok(())
    }
}
