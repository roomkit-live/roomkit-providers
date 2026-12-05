//! A decoder belongs to one stream. Only the model weights are shared.
use super::SherpaOnnxSttConfig;
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TranscriptionResult},
};
use sherpa_onnx::{OnlineRecognizer, OnlineStream};
use std::{collections::VecDeque, sync::Arc};

const RATE: i32 = 16_000;
const LATENCY: &str = "roomkit_providers_sherpa_onnx::latency";
pub(super) struct Decoder {
    stream: OnlineStream,
    model: Arc<OnlineRecognizer>,
    last_partial: String,
    label: String,
    language: Option<String>,
    remaining_tail: usize,
    received_audio: bool,
}

impl Decoder {
    pub(super) fn new(
        model: Arc<OnlineRecognizer>,
        config: &SherpaOnnxSttConfig,
        language: &str,
    ) -> Self {
        let stream = model.create_stream();
        if config.language.per_stream() {
            stream.set_option("language", language);
        }
        Self {
            stream,
            label: config.name().to_owned(),
            language: config.result_language(),
            remaining_tail: usize::from(config.tail_padding_ms) * 16,
            model,
            last_partial: String::new(),
            received_audio: false,
        }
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
        let samples: Vec<_> = chunk
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
            .collect();
        self.stream.accept_waveform(RATE, &samples);
        while self.model.is_ready(&self.stream) {
            self.model.decode(&self.stream);
            let endpoint = self.model.is_endpoint(&self.stream);
            self.observe(endpoint, out)?;
            if endpoint {
                self.model.reset(&self.stream);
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
        let count = self.remaining_tail.min(SILENCE.len());
        if count > 0 {
            self.stream
                .accept_waveform(RATE, SILENCE.get(..count).ok_or("invalid tail block")?);
            self.remaining_tail -= count;
        }
        let done = self.remaining_tail == 0;
        if done {
            self.stream.input_finished();
        }
        while self.model.is_ready(&self.stream) {
            self.model.decode(&self.stream);
        }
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
        let result = self
            .model
            .get_result(&self.stream)
            .ok_or("cannot read sherpa-onnx transcription")?;
        let text = result.text.trim();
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
