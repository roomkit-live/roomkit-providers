//! Per-attachment reference conversion and capture alignment, off the device callbacks.
use super::{
    echo_taps::{Captured, Reference},
    lock,
};
use bytes::Bytes;
use roomkit::{
    ChannelError,
    voice::{AecProvider, AudioFrame, pipeline::PcmRateConverter},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub(super) struct EchoStream {
    engine: Arc<dyn AecProvider>,
    stream: String,
    rate: u32,
    output_rate: u32,
    state: Mutex<Option<State>>,
    // Device samples that never reached the canceller, each at its own rate.
    lost_reference: AtomicU64,
    lost_capture: AtomicU64,
}
struct State {
    started: bool,
    missing: i64,
    resampler: Option<PcmRateConverter>,
    playout_delay: Option<Duration>,
    diagnostic: Option<Reference>,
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
            output_rate,
            lost_reference: AtomicU64::new(0),
            lost_capture: AtomicU64::new(0),
            state: Mutex::new(Some(State {
                resampler,
                started: false,
                missing: 0,
                playout_delay: None,
                diagnostic: None,
            })),
        })
    }
    pub(super) fn lose_reference(&self, pcm: &[u8]) {
        self.lost_reference
            .fetch_add(pcm.len() as u64 / 2, Ordering::Relaxed);
    }
    pub(super) fn lose_capture(&self, pcm: &[u8]) {
        self.lost_capture
            .fetch_add(pcm.len() as u64 / 2, Ordering::Relaxed);
    }
    /// How many more samples the reference has lost than the capture, at the capture
    /// rate. Read when a block is queued, it counts the losses that came before it.
    pub(super) fn missing(&self) -> i64 {
        let reference = self.lost_reference.load(Ordering::Relaxed);
        let reference = reference * u64::from(self.rate) / u64::from(self.output_rate);
        reference.cast_signed() - self.lost_capture.load(Ordering::Relaxed).cast_signed()
    }
    /// Silence stands in for what one side lost and the other did not: the canceller
    /// cannot follow a delay that moves.
    fn keep_in_step(&self, state: &mut State, missing: i64) {
        let owed = missing - std::mem::replace(&mut state.missing, missing);
        if owed != 0 {
            let silence = self.silence(owed.unsigned_abs());
            if owed > 0 {
                self.feed(state, &silence);
            } else {
                if let Some(tap) = &mut state.diagnostic {
                    tap.discard(silence.data.len());
                }
                self.engine.process(silence, &self.stream);
            }
        }
    }
    fn silence(&self, samples: u64) -> AudioFrame {
        let bytes = usize::try_from(samples * 2).unwrap_or_default();
        self.frame(vec![0; bytes].into())
    }
    fn feed(&self, state: &mut State, frame: &AudioFrame) {
        self.engine.feed_reference(frame, &self.stream);
        if let Some(tap) = &mut state.diagnostic {
            tap.feed(frame);
        }
    }

    pub(super) fn reference(
        &self,
        bytes: Bytes,
        delay: Option<Duration>,
        missing: i64,
        tapping: bool,
    ) {
        let mut state = lock(&self.state);
        let Some(state) = state.as_mut() else { return };
        state.enable_taps(tapping);
        self.start(state);
        self.keep_in_step(state, missing);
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
            self.feed(state, &self.frame(data));
        }
    }
    pub(super) fn process(
        &self,
        data: Bytes,
        age: Option<Duration>,
        missing: i64,
        tapping: bool,
        heard: bool,
    ) -> Captured {
        let mut state = lock(&self.state);
        let Some(state) = state.as_mut() else {
            return data.into();
        };
        state.enable_taps(tapping);
        self.start(state);
        self.keep_in_step(state, missing);
        let mut frame = self.frame(data);
        if let (Some(output), Some(input)) = (state.playout_delay, age) {
            let delay = u64::try_from((output + input).as_millis()).unwrap_or(u64::MAX);
            frame
                .metadata
                .insert("stream_delay_ms".into(), delay.into());
        }
        let taps = state.diagnostic.as_mut().and_then(|tap| {
            if heard {
                Some((frame.clone(), self.frame(tap.take(frame.data.len()))))
            } else {
                tap.discard(frame.data.len());
                None
            }
        });
        Captured {
            pcm: self.engine.process(frame, &self.stream).data,
            taps,
        }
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

impl State {
    fn enable_taps(&mut self, enabled: bool) {
        if enabled {
            self.diagnostic.get_or_insert_with(Reference::default);
        } else {
            self.diagnostic = None;
        }
    }
}
