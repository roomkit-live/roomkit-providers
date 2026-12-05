//! Local, per-microphone neural speech detection.
mod config;
mod stream;
pub use config::SherpaOnnxVadConfig;

use roomkit::{
    ChannelError,
    voice::{
        AudioFrame,
        pipeline::{VadConfig, VadEvent, VadProvider},
    },
};
use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};
use stream::Stream;

const TEN_SHA256: &str = "718cb7eef47e3cf5ddbe7e967a7503f46b8b469c0706872f494dfa921b486206";

struct Registry {
    model: tempfile::TempPath,
    config: SherpaOnnxVadConfig,
    streams: HashMap<String, Arc<Mutex<Stream>>>,
}

/// A Sherpa-ONNX TEN-VAD detector for mono 16 kHz PCM16 microphone streams.
pub struct SherpaOnnxVadProvider {
    registry: Mutex<Option<Registry>>,
}
impl fmt::Debug for SherpaOnnxVadProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SherpaOnnxVadProvider")
            .finish_non_exhaustive()
    }
}
impl SherpaOnnxVadProvider {
    /// Open the TEN-VAD export from RoomKit's local model catalog.
    ///
    /// # Errors
    /// Returns an error for a missing or incompatible model or invalid settings.
    pub fn new(model: impl AsRef<Path>, config: SherpaOnnxVadConfig) -> Result<Self, ChannelError> {
        Self::from_export(model, TEN_SHA256, config)
    }

    /// Open a trusted TEN-VAD ONNX export identified by its SHA-256 digest.
    /// The export must implement the native 16 kHz, 256-sample TEN-VAD model interface.
    ///
    /// # Errors
    /// Returns an error for invalid settings, a missing file or a digest mismatch.
    pub fn from_export(
        model: impl AsRef<Path>,
        sha256: &str,
        config: SherpaOnnxVadConfig,
    ) -> Result<Self, ChannelError> {
        config.validate()?;
        // The native detector opens the path separately for each stream. Keep the
        // same verified bytes available even if the shared model cache is replaced.
        let path = model.as_ref();
        let mut source = std::fs::File::open(path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let mut snapshot = tempfile::Builder::new()
            .prefix("roomkit-ten-")
            .suffix(".onnx")
            .tempfile()?;
        std::io::copy(&mut source, &mut snapshot)?;
        let snapshot = snapshot.into_temp_path();
        crate::model_file::verified(&snapshot, sha256)
            .map_err(|e| format!("TEN-VAD model {}: {e}", path.display()))?;
        Ok(Self {
            registry: Mutex::new(Some(Registry {
                model: snapshot,
                config,
                streams: HashMap::new(),
            })),
        })
    }

    fn stream(&self, id: &str) -> Result<Arc<Mutex<Stream>>, ChannelError> {
        let mut guard = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = guard.as_mut().ok_or("TEN-VAD is closed")?;
        if let Some(stream) = reg.streams.get(id) {
            return Ok(Arc::clone(stream));
        }
        let stream = Arc::new(Mutex::new(Stream::new(
            reg.model
                .to_str()
                .ok_or("TEN-VAD needs a UTF-8 model path")?,
            &reg.config,
        )?));
        reg.streams.insert(id.into(), Arc::clone(&stream));
        Ok(stream)
    }
}
impl VadProvider for SherpaOnnxVadProvider {
    fn name(&self) -> &'static str {
        "SherpaOnnxVAD"
    }
    fn process(&self, frame: &AudioFrame, stream: &str) -> Result<Option<VadEvent>, ChannelError> {
        if (frame.sample_rate, frame.channels, frame.sample_width) != (16_000, 1, 2)
            || !frame.data.len().is_multiple_of(2)
        {
            return Err("TEN-VAD requires aligned mono 16 kHz PCM16".into());
        }
        if frame.data.is_empty() {
            return Ok(None);
        }
        self.stream(stream)?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .process(&frame.data)
    }
    fn configure(&self, config: &VadConfig) -> Result<(), ChannelError> {
        let mut guard = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        let reg = guard.as_mut().ok_or("TEN-VAD is closed")?;
        reg.config = reg.config.configured(config)?;
        Ok(())
    }
    fn reset(&self, stream: &str) {
        if let Some(reg) = self
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            reg.streams.remove(stream);
        }
    }
    fn close(&self) {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}
