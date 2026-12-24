//! WebRTC adaptive digital gain, independent of echo cancellation and device I/O.
use roomkit::{
    ChannelError,
    voice::{AgcProvider, AudioFrame},
};
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{AdaptiveDigital, GainController2},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct Sessions {
    streams: HashMap<String, Arc<Mutex<Option<GainStream>>>>,
    closed: bool,
}

/// WebRTC AGC2 with adaptive digital gain and its peak limiter. Each stream keeps
/// independent state. Capture callbacks may split the native 10 ms blocks.
#[derive(Debug, Default)]
pub struct WebRtcAgcProvider {
    sessions: Mutex<Sessions>,
}

impl AgcProvider for WebRtcAgcProvider {
    fn name(&self) -> &'static str {
        "webrtc_agc2"
    }

    fn process(&self, frame: &AudioFrame, stream: &str) -> Result<AudioFrame, ChannelError> {
        if frame.data.is_empty() {
            return Ok(frame.clone());
        }
        if frame.sample_width != 2
            || !matches!(frame.channels, 1 | 2)
            || !matches!(frame.sample_rate, 8_000 | 16_000 | 32_000 | 44_100 | 48_000)
            || !frame
                .data
                .len()
                .is_multiple_of(2 * usize::from(frame.channels))
        {
            self.reset(stream);
            return Err(
                "WebRTC AGC2 expects aligned mono or stereo PCM16 at 8, 16, 32, 44.1 or 48 kHz"
                    .into(),
            );
        }
        let slot = {
            let mut sessions = lock(&self.sessions);
            if sessions.closed {
                return Ok(frame.clone());
            }
            if let Some(slot) = sessions.streams.get(stream) {
                Arc::clone(slot)
            } else {
                Arc::clone(sessions.streams.entry(stream.to_owned()).or_default())
            }
        };
        let format = StreamConfig::new(frame.sample_rate, frame.channels);
        let mut current = lock(&slot);
        if current.as_ref().is_some_and(|s| s.format != format) {
            *current = None;
        }
        let result = current
            .get_or_insert_with(|| GainStream::new(format))
            .process(frame);
        if result.is_err() {
            *current = None;
        }
        result
    }

    fn reset(&self, stream: &str) {
        lock(&self.sessions).streams.remove(stream);
    }
    fn close(&self) {
        let mut sessions = lock(&self.sessions);
        sessions.closed = true;
        sessions.streams.clear();
    }
}

#[derive(Debug)]
struct GainStream {
    format: StreamConfig,
    processor: AudioProcessing,
    input: Vec<i16>,
    processed: Vec<i16>,
    last_gain: f64,
}

impl GainStream {
    fn new(format: StreamConfig) -> Self {
        let processor = AudioProcessing::builder()
            .capture_config(format)
            .render_config(format)
            .config(Config {
                gain_controller2: Some(GainController2 {
                    adaptive_digital: Some(AdaptiveDigital::default()),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .build();
        let n = format.num_samples();
        Self {
            format,
            processor,
            input: Vec::with_capacity(n),
            processed: vec![0; n],
            last_gain: 1.0,
        }
    }

    fn process(&mut self, frame: &AudioFrame) -> Result<AudioFrame, ChannelError> {
        let mut data = Vec::with_capacity(frame.data.len());
        let mut remaining = frame.data.as_ref();
        while !remaining.is_empty() {
            let prior = self.input.len();
            let count = (self.processed.len() - prior).min(remaining.len() / 2);
            let (next, rest) = remaining.split_at(count * 2);
            self.input.extend(
                next.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| i16::from_le_bytes(*s)),
            );
            if self.input.len() == self.processed.len() {
                self.finish_block(prior, &mut data)?;
            } else {
                // A synchronous frame cannot wait for the next callback.
                append_with_gain(&mut data, self.input.split_at(prior).1, self.last_gain);
            }
            remaining = rest;
        }
        let before_energy = pcm_energy(&frame.data);
        let after_energy = pcm_energy(&data);
        let mut out = frame.clone();
        out.data = data.into();
        if before_energy > 0.0 && after_energy > 0.0 {
            out.metadata.insert(
                "gain_applied_db".into(),
                (10.0 * (after_energy / before_energy).log10()).into(),
            );
        } else if before_energy == 0.0 && after_energy == 0.0 {
            out.metadata.insert("gain_applied_db".into(), 0.0.into());
        }
        Ok(out)
    }

    fn finish_block(&mut self, prior: usize, data: &mut Vec<u8>) -> Result<(), ChannelError> {
        self.processor
            .process_capture_i16(&self.input, &mut self.processed)?;
        let input_power = energy(&self.input);
        let output_power = energy(&self.processed);
        if input_power > 0.0 && output_power > 0.0 {
            let max_gain_db = f64::from(AdaptiveDigital::default().max_gain_db);
            self.last_gain = (output_power / input_power)
                .sqrt()
                .min(10_f64.powf(max_gain_db / 20.0));
        }
        // Sonora resamples 8 and 44.1 kHz internally. Apply its gain to the
        // original PCM at these rates so partial callbacks stay on one clock.
        if matches!(self.format.sample_rate_hz(), 8_000 | 44_100) {
            append_with_gain(data, self.input.split_at(prior).1, self.last_gain);
        } else {
            for sample in self.processed.split_at(prior).1 {
                data.extend_from_slice(&sample.to_le_bytes());
            }
        }
        self.input.clear();
        Ok(())
    }
}

fn energy(samples: &[i16]) -> f64 {
    samples.iter().map(|&s| f64::from(s).powi(2)).sum()
}

fn pcm_energy(bytes: &[u8]) -> f64 {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| f64::from(i16::from_le_bytes(*s)).powi(2))
        .sum()
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "peak-limited and rounded PCM16"
)]
fn append_with_gain(data: &mut Vec<u8>, samples: &[i16], gain: f64) {
    // A loud syllable can arrive before the next block updates the limiter.
    let (low, high) = samples
        .iter()
        .fold((-1_i16, 1_i16), |(lo, hi), &s| (lo.min(s), hi.max(s)));
    let gain = gain
        .min(f64::from(i16::MIN) / f64::from(low))
        .min(f64::from(i16::MAX) / f64::from(high));
    for &sample in samples {
        let amplified = (f64::from(sample) * gain).round() as i16;
        data.extend_from_slice(&amplified.to_le_bytes());
    }
}

#[cfg(test)]
mod tests;
