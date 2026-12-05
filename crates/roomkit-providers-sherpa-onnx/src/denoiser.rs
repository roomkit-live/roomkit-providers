pub(crate) mod model;
mod reference;
use super::stream::{RATE, Stream};
use model::Model;
use roomkit::{
    ChannelError,
    voice::{AudioFrame, pipeline::DenoiserProvider},
};
use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, Once, PoisonError},
};

type Slot = Arc<Mutex<Option<Stream>>>;
#[derive(Default)]
struct Pool {
    streams: HashMap<String, Slot>,
    idle: Vec<Stream>,
}

/// A streaming noise suppressor with a separate recurrent state per microphone.
pub struct SherpaOnnxDenoiserProvider {
    model: Model,
    pool: Mutex<Option<Pool>>,
    unsupported: Once,
}
impl fmt::Debug for SherpaOnnxDenoiserProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxDenoiserProvider")
            .field("model", &self.model.name())
            .finish_non_exhaustive()
    }
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SherpaOnnxDenoiserProvider {
    /// Open RoomKit's local `dpdfnet2.onnx` preset (16 kHz, CPU).
    /// Download it once with `python -m roomkit.local_models download dpdfnet2`.
    ///
    /// # Errors
    /// The model is missing, is a different export, or cannot be opened.
    pub fn dpdfnet2(model: impl AsRef<Path>) -> Result<Self, ChannelError> {
        Self::new(Model::dpdfnet2(model.as_ref())?)
    }

    /// Isolate one speaker using the official streaming `VoxLock` 1.2.0 INT8 model directory.
    /// Pass a reference WAV with at least three seconds of that speaker, or let each
    /// microphone learn its speaker from the first three seconds of detected speech.
    ///
    /// # Errors
    /// The weights are missing or incompatible, or a supplied reference cannot be used.
    pub fn voxlock(
        model_dir: impl AsRef<Path>,
        voice_sample: Option<&Path>,
    ) -> Result<Self, ChannelError> {
        Self::new(Model::voxlock(model_dir.as_ref(), voice_sample)?)
    }

    fn new(model: Model) -> Result<Self, ChannelError> {
        let first = Stream::load(&model)?;
        let pool = Pool {
            idle: vec![first],
            ..Default::default()
        };
        Ok(Self {
            model,
            pool: Mutex::new(Some(pool)),
            unsupported: Once::new(),
        })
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

impl DenoiserProvider for SherpaOnnxDenoiserProvider {
    fn name(&self) -> &'static str {
        "SherpaOnnxDenoiser"
    }

    fn process(&self, frame: &AudioFrame, stream: &str) -> Result<AudioFrame, ChannelError> {
        if frame.sample_rate != RATE
            || frame.channels != 1
            || frame.sample_width != 2
            || !frame.data.len().is_multiple_of(2)
        {
            self.unsupported.call_once(|| {
                tracing::warn!(
                    model = self.model.name(),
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
