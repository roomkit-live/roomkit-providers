//! Keep the voice nearest to the microphone with Nearfield, locally on the CPU.
mod frames;
mod model;
mod stream;

use model::Model;
use roomkit::{
    ChannelError,
    voice::{AudioFrame, pipeline::DenoiserProvider},
};
// Link the same native ONNX Runtime that Sherpa uses.
use sherpa_onnx_sys as _;
use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, Once, PoisonError},
};
use stream::Stream;

const RATE: u32 = 16_000;

type Slot = Arc<Mutex<Option<Stream>>>;

#[derive(Default)]
struct Pool {
    streams: HashMap<String, Slot>,
    idle: Vec<Stream>,
}

/// Removes noise and background voices, with a separate state per microphone.
///
/// The model follows the nearest voice it has heard so far in the stream. No
/// voice sample is needed. A voice that speaks before the caller passes until
/// the caller's first word.
pub struct NearfieldDenoiserProvider {
    model: Model,
    pool: Mutex<Option<Pool>>,
    unsupported: Once,
}

impl fmt::Debug for NearfieldDenoiserProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NearfieldDenoiserProvider")
            .field("model", &self.model.name)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl NearfieldDenoiserProvider {
    /// Open `nearfield-v2.3.1.onnx`: 48 ms of delay, removes the most background.
    /// Download it once with `roomkit-local-models download nearfield-fast-v2.3.1`.
    ///
    /// # Errors
    /// The file is missing, is a different export, or cannot be opened.
    pub fn fast(model: impl AsRef<Path>) -> Result<Self, ChannelError> {
        Self::new(Model::fast(model.as_ref())?)
    }

    /// Open `nearfield-v2.3-best.onnx`: 80 ms of delay, keeps more of the caller.
    /// Download it once with `roomkit-local-models download nearfield-best-v2.3`.
    ///
    /// # Errors
    /// The file is missing, is a different export, or cannot be opened.
    pub fn best(model: impl AsRef<Path>) -> Result<Self, ChannelError> {
        Self::new(Model::best(model.as_ref())?)
    }

    fn new(model: Model) -> Result<Self, ChannelError> {
        let first = Stream::load(&model)?;
        Ok(Self {
            model,
            pool: Mutex::new(Some(Pool {
                idle: vec![first],
                ..Default::default()
            })),
            unsupported: Once::new(),
        })
    }

    /// The fixed delay of the returned audio, in milliseconds.
    pub fn delay_ms(&self) -> u32 {
        self.model.delay_ms()
    }

    fn slot(&self, id: &str) -> Option<Slot> {
        let mut guard = lock(&self.pool);
        let pool = guard.as_mut()?;
        if let Some(slot) = pool.streams.get(id) {
            return Some(Arc::clone(slot));
        }
        let slot = Arc::new(Mutex::new(pool.idle.pop()));
        pool.streams.insert(id.to_owned(), Arc::clone(&slot));
        Some(slot)
    }
}

impl DenoiserProvider for NearfieldDenoiserProvider {
    fn name(&self) -> &'static str {
        "NearfieldDenoiser"
    }

    fn process(&self, frame: &AudioFrame, stream: &str) -> Result<AudioFrame, ChannelError> {
        if frame.sample_rate != RATE
            || frame.channels != 1
            || frame.sample_width != 2
            || !frame.data.len().is_multiple_of(2)
        {
            self.unsupported.call_once(|| {
                tracing::warn!(
                    model = self.model.name,
                    "expected mono 16 kHz PCM16, forwarding other formats"
                );
            });
            return Ok(frame.clone());
        }
        if frame.data.is_empty() {
            return Ok(frame.clone());
        }
        let Some(slot) = self.slot(stream) else {
            return Ok(frame.clone());
        };
        let mut state = lock(&slot);
        let engine = match state.as_mut() {
            Some(engine) => engine,
            None => state.insert(Stream::load(&self.model)?),
        };
        let mut out = frame.clone();
        out.data = engine.process(&frame.data)?.into();
        out.metadata.insert("noise_suppressed".into(), true.into());
        Ok(out)
    }

    fn reset(&self, stream: &str) {
        let slot = lock(&self.pool)
            .as_mut()
            .and_then(|pool| pool.streams.remove(stream));
        // An in-flight frame can finish on its old state without touching a new session.
        if let Some(slot) = slot
            && let Some(mutex) = Arc::into_inner(slot)
            && let Some(mut engine) = mutex.into_inner().unwrap_or_else(PoisonError::into_inner)
        {
            engine.reset();
            if let Some(pool) = lock(&self.pool).as_mut() {
                pool.idle.push(engine);
            }
        }
    }

    fn close(&self) {
        lock(&self.pool).take();
    }
}
