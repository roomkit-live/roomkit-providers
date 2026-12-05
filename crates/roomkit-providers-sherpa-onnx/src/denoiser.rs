use super::stream::{RATE, Stream};
use roomkit::{
    ChannelError,
    voice::{AudioFrame, pipeline::DenoiserProvider},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt,
    fs::File,
    io::Read,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, Once, PoisonError},
};

// The 16 kHz export in RoomKit's local-model catalog.
const MODEL_SHA256: [u8; 32] = [
    0xce, 0x35, 0xd6, 0x02, 0x5f, 0xc7, 0x1d, 0xf0, 0xef, 0x10, 0xd1, 0x54, 0x0e, 0x1b, 0x79, 0x16,
    0x83, 0x7b, 0xbf, 0xe5, 0xf6, 0x89, 0x6d, 0xeb, 0x74, 0x45, 0x08, 0xd2, 0xca, 0xd4, 0x87, 0xa9,
];

type Slot = Arc<Mutex<Option<Stream>>>;
#[derive(Default)]
struct Pool {
    streams: HashMap<String, Slot>,
    idle: Vec<Stream>,
}

/// A streaming noise suppressor with a separate recurrent state per microphone.
pub struct SherpaOnnxDenoiserProvider {
    model: String,
    pool: Mutex<Option<Pool>>,
    unsupported: Once,
}
impl fmt::Debug for SherpaOnnxDenoiserProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxDenoiserProvider")
            .field("model", &self.model)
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
        let path = model.as_ref().canonicalize()?;
        let model = path
            .to_str()
            .ok_or("sherpa-onnx needs a UTF-8 model path")?
            .to_owned();
        // Passing an incompatible ONNX export to the native constructor can terminate the host.
        let mut file = File::open(path)?;
        let mut hash = Sha256::new();
        let mut buf = [0u8; 8192];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(buf.get(..n).ok_or("invalid model read size")?);
        }
        if hash.finalize().as_slice() != MODEL_SHA256 {
            return Err("expected the dpdfnet2.onnx file from the RoomKit model catalog".into());
        }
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
                tracing::warn!("DPDFNet2 expects mono 16 kHz PCM16, forwarding other formats");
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
