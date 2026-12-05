//! WebRTC processes two synchronized streams of ten-millisecond blocks.
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{EchoCanceller, EchoCanceller3Config},
};
use std::collections::VecDeque;

#[derive(Debug)]
pub(super) struct Blocks {
    pub(super) rate: u32,
    ap: AudioProcessing,
    capture: Vec<f32>,
    render: Vec<f32>,
    scratch: Vec<f32>,
    output: VecDeque<i16>,
    delayed: bool,
    direct: Option<super::direct::DirectEcho>,
}
impl Blocks {
    pub(super) fn new(rate: u32, speech_recognition: bool) -> Self {
        let format = StreamConfig::new(rate, 1);
        let n = format.num_frames();
        let mut builder = AudioProcessing::builder();
        if speech_recognition {
            // Before adaptation, assuming full speaker level at the microphone
            // suppresses the first consonants of a caller speaking over a reply.
            // Start the echo path estimate at -20 dB; the filter still adapts.
            let mut tuning = EchoCanceller3Config::default();
            tuning.ep_strength.default_gain = 0.1;
            builder = builder.echo_canceller3_config(tuning);
        }
        let ap = builder
            .config(Config {
                echo_canceller: Some(EchoCanceller::default()),
                ..Default::default()
            })
            .capture_config(format)
            .render_config(format)
            .build();
        Self {
            rate,
            ap,
            capture: Vec::with_capacity(n),
            render: Vec::with_capacity(n),
            scratch: vec![0.; n],
            output: VecDeque::new(),
            delayed: false,
            direct: speech_recognition.then(|| super::direct::DirectEcho::new(n)),
        }
    }
    pub(super) fn clear_timeline(&mut self) {
        if let Some(direct) = &mut self.direct {
            direct.clear();
        }
        self.capture.clear();
        self.render.clear();
        self.output.clear();
        self.delayed = false;
    }
    pub(super) fn feed(&mut self, pcm: &[u8]) -> Result<(), sonora::Error> {
        let n = self.scratch.len();
        for sample in samples(pcm) {
            self.render.push(sample);
            if self.render.len() == n {
                if let Some(direct) = &mut self.direct {
                    direct.feed(&self.render);
                }
                self.ap
                    .process_render_f32(&[&self.render], &mut [&mut self.scratch])?;
                self.render.clear();
            }
        }
        Ok(())
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Conversion back to PCM16 intentionally rounds and saturates each processed sample."
    )]
    pub(super) fn process(&mut self, pcm: &[u8], delay: u16) -> Result<Vec<u8>, sonora::Error> {
        let n = self.scratch.len();
        let count = pcm.len() / 2;
        // One block of latency covers any future device callback boundary.
        if !count.is_multiple_of(n) && !self.delayed {
            self.output.resize(n, 0);
            self.delayed = true;
        }
        for sample in samples(pcm) {
            self.capture.push(sample);
            if self.capture.len() == n {
                self.ap.set_stream_delay_ms(i32::from(delay.min(500)))?;
                self.ap
                    .process_capture_f32(&[&self.capture], &mut [&mut self.scratch])?;
                // Keep AEC3 adapted to the original acoustic path, including
                // simultaneous speech. Compare both residuals in the same block.
                if let Some(direct) = &mut self.direct
                    && direct.subtract(&mut self.capture)
                    && power(&self.capture) < power(&self.scratch)
                {
                    self.scratch.copy_from_slice(&self.capture);
                }
                self.capture.clear();
                self.output
                    .extend(self.scratch.iter().map(|s| (s * 32_768.0).round() as i16));
            }
        }
        Ok(self
            .output
            .drain(..count)
            .flat_map(i16::to_le_bytes)
            .collect())
    }
}
fn samples(pcm: &[u8]) -> impl Iterator<Item = f32> {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .map(|s| f32::from(i16::from_le_bytes(*s)) / 32_768.0)
}

fn power(block: &[f32]) -> f32 {
    block.iter().map(|s| s * s).sum()
}
