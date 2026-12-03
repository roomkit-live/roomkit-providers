//! Per-attachment reference conversion and capture alignment, off the device callbacks.
use super::lock;
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AecProvider, AudioFrame, pipeline::PcmRateConverter},
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub(super) struct EchoStream {
    engine: Arc<dyn AecProvider>,
    stream: String,
    rate: u32,
    state: Mutex<Option<State>>,
}
struct State {
    started: bool,
    resampler: Option<PcmRateConverter>,
    playout_delay: Option<Duration>,
}
impl EchoStream {
    pub(super) fn new(
        engine: Arc<dyn AecProvider>,
        stream: String,
        rate: u32,
        output_rate: u32,
    ) -> Result<Self, ChannelError> {
        let resampler = (rate != output_rate)
            .then(|| PcmRateConverter::new(output_rate, rate))
            .transpose()?;
        Ok(Self {
            engine,
            stream,
            rate,
            state: Mutex::new(Some(State {
                resampler,
                started: false,
                playout_delay: None,
            })),
        })
    }
    pub(super) fn reference(&self, bytes: Bytes, delay: Option<Duration>) {
        let mut state = lock(&self.state);
        let Some(state) = state.as_mut() else { return };
        self.start(state);
        state.playout_delay = delay;
        let data = match &mut state.resampler {
            Some(r) => match r.push(bytes) {
                Ok(pcm) => pcm,
                Err(error) => {
                    tracing::warn!(%error, "discarding malformed echo reference");
                    return;
                }
            },
            None => bytes,
        };
        if !data.is_empty() {
            self.engine.feed_reference(&self.frame(data), &self.stream);
        }
    }
    pub(super) fn process(&self, data: Bytes, age: Option<Duration>) -> Bytes {
        let mut state = lock(&self.state);
        let Some(state) = state.as_mut() else {
            return data;
        };
        self.start(state);
        let mut frame = self.frame(data);
        if let (Some(output), Some(input)) = (state.playout_delay, age) {
            let delay = u64::try_from((output + input).as_millis()).unwrap_or(u64::MAX);
            frame
                .metadata
                .insert("stream_delay_ms".into(), delay.into());
        }
        self.engine.process(frame, &self.stream).data
    }
    fn start(&self, state: &mut State) {
        if !state.started {
            self.engine.set_stream_active(&self.stream, true);
            state.started = true;
        }
    }
    fn frame(&self, data: Bytes) -> AudioFrame {
        AudioFrame {
            data,
            sample_rate: self.rate,
            channels: 1,
            sample_width: 2,
            timestamp_ms: None,
            metadata: roomkit::model::Metadata::new(),
        }
    }
    pub(super) fn end(&self) {
        let mut state = lock(&self.state);
        if state.take().is_some() {
            // The default per-stream activation delegates to global activation.
            // Reset only this key while other sessions still use the engine.
            self.engine.reset(&self.stream);
        }
    }
}
