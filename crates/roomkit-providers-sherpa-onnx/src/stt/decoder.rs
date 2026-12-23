//! A decoder belongs to one stream. Only the model weights are shared.
use super::{
    SherpaOnnxSttOptions,
    ffi::{Model, Stream},
};
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TranscriptionResult},
};

use std::{collections::VecDeque, sync::Arc};

const LATENCY: &str = "roomkit_providers_sherpa_onnx::latency";
pub(super) struct Decoder {
    stream: Stream,
    rate: i32,
    tail_seconds: f64,
    endpoints: bool,
    last_partial: String,
    label: String,
    language: Option<String>,
    remaining_tail: usize,
    received_audio: bool,
}

impl Decoder {
    pub(super) fn new(
        model: Arc<Model>,
        config: &SherpaOnnxSttOptions,
        label: &str,
        prompt: Option<&str>,
        language: Option<String>,
        endpoints: bool,
    ) -> Result<Self, ChannelError> {
        Ok(Self {
            stream: Stream::new(model, prompt)?,
            label: label.to_owned(),
            language,
            rate: config.sample_rate,
            tail_seconds: config.tail_padding_s,
            endpoints: endpoints && config.enable_endpoint_detection,
            remaining_tail: 0,
            last_partial: String::new(),
            received_audio: false,
        })
    }

    pub(super) fn feed(
        &mut self,
        chunk: &AudioChunk,
        out: &mut VecDeque<TranscriptionResult>,
    ) -> Result<(), ChannelError> {
        if chunk.data.is_empty() {
            return Ok(());
        }
        self.received_audio = true;
        self.rate = i32::try_from(chunk.sample_rate)?;
        self.stream.feed(self.rate, &samples(chunk))?;
        while self.stream.decode_one() {
            let endpoint = self.endpoints && self.stream.endpoint();
            self.observe(endpoint, out)?;
            if endpoint {
                self.stream.reset();
            }
        }
        Ok(())
    }

    // Bound native work in flight after cancellation even with a long custom tail.
    pub(super) fn finish_block(
        &mut self,
        out: &mut VecDeque<TranscriptionResult>,
    ) -> Result<bool, ChannelError> {
        const SILENCE: [f32; super::BLOCK_BYTES / 2] = [0.0; super::BLOCK_BYTES / 2];
        if !self.received_audio {
            return Ok(true);
        }
        if self.remaining_tail == 0 {
            self.remaining_tail = std::time::Duration::try_from_secs_f64(self.tail_seconds)?
                .as_nanos()
                .checked_mul(u128::try_from(self.rate)?)
                .ok_or("invalid tail length")?
                .div_euclid(1_000_000_000)
                .try_into()?;
        }
        let count = self.remaining_tail.min(SILENCE.len());
        if count > 0 {
            self.stream
                .feed(self.rate, SILENCE.get(..count).ok_or("invalid tail block")?)?;
            self.remaining_tail -= count;
        }
        let done = self.remaining_tail == 0;
        if done {
            self.stream.finish();
        }
        while self.stream.decode_one() {}
        if done {
            self.observe(true, out)?;
        }
        Ok(done)
    }

    fn observe(
        &mut self,
        end: bool,
        out: &mut VecDeque<TranscriptionResult>,
    ) -> Result<(), ChannelError> {
        let result = self.stream.text()?;
        let text = result.trim();
        if !text.is_empty() && (end || text != self.last_partial) {
            if end {
                tracing::debug!(target: LATENCY, model = %self.label, "Sherpa-ONNX final transcript");
            } else if self.last_partial.is_empty() {
                tracing::debug!(target: LATENCY, model = %self.label, "Sherpa-ONNX first partial transcript");
            }
            out.push_back(TranscriptionResult {
                is_final: end,
                is_speech_end: end,
                language: self.language.clone(),
                ..TranscriptionResult::new(text)
            });
        }
        self.last_partial.clear();
        if !end {
            self.last_partial.push_str(text);
        }
        Ok(())
    }
}

pub(super) fn samples(chunk: &AudioChunk) -> Vec<f32> {
    chunk
        .data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
        .collect()
}
