//! A decoder belongs to one stream. Only the model weights are shared.
use roomkit::{
    ChannelError,
    voice::{AudioChunk, TranscriptionResult},
};
use sherpa_onnx::{OnlineRecognizer, OnlineStream};
use std::{collections::VecDeque, sync::Arc};

const RATE: i32 = 16_000;
const LATENCY: &str = "roomkit_providers_sherpa_onnx::latency";
// Kroko needs this much acoustic context to finish the last word at EOF.
static TAIL: [f32; 24_000] = [0.0; 24_000];

pub(super) struct Decoder {
    stream: OnlineStream,
    model: Arc<OnlineRecognizer>,
    last_partial: String,
    received_audio: bool,
}

impl Decoder {
    pub(super) fn new(model: Arc<OnlineRecognizer>) -> Self {
        Self {
            stream: model.create_stream(),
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

    pub(super) fn finish(
        &mut self,
        out: &mut VecDeque<TranscriptionResult>,
    ) -> Result<(), ChannelError> {
        if self.received_audio {
            self.stream.accept_waveform(RATE, &TAIL);
            self.stream.input_finished();
            while self.model.is_ready(&self.stream) {
                self.model.decode(&self.stream);
            }
            self.observe(true, out)?;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        end: bool,
        out: &mut VecDeque<TranscriptionResult>,
    ) -> Result<(), ChannelError> {
        let result = self
            .model
            .get_result(&self.stream)
            .ok_or("cannot read Kroko transcription")?;
        let text = result.text.trim();
        if !text.is_empty() && (end || text != self.last_partial) {
            if end {
                tracing::debug!(target: LATENCY, "Kroko final transcript");
            } else if self.last_partial.is_empty() {
                tracing::debug!(target: LATENCY, "Kroko first partial transcript");
            }
            out.push_back(TranscriptionResult {
                is_final: end,
                is_speech_end: end,
                language: Some("fr".into()),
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
