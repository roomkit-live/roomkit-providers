//! Capture a supplied voice once, before opening any microphone streams.
use roomkit::ChannelError;
use sherpa_onnx::Wave;
use std::path::Path;
use tempfile::NamedTempFile;

pub(crate) struct Reference {
    samples: Vec<f32>,
    rate: i32,
}

impl Reference {
    pub(super) fn read(path: &Path) -> Result<Self, ChannelError> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("cannot open VoxLock reference {}: {e}", path.display()))?;
        let path = path
            .to_str()
            .ok_or("VoxLock needs a UTF-8 reference WAV path")?;
        let wav = Wave::read(path).ok_or("cannot read VoxLock reference WAV")?;
        let rate = wav.sample_rate();
        let samples_per_second = usize::try_from(rate)?;
        if samples_per_second == 0 || wav.samples().len() < samples_per_second.saturating_mul(3) {
            return Err("VoxLock needs at least three seconds of reference audio".into());
        }
        // Sherpa searches only the first 30 seconds for its enrollment clip.
        let end = wav
            .samples()
            .len()
            .min(samples_per_second.saturating_mul(30));
        let (source, _) = wav.samples().split_at(end);
        Ok(Self {
            samples: source.to_vec(),
            rate,
        })
    }

    pub(super) fn wav(&self) -> Result<NamedTempFile, ChannelError> {
        // The safe Rust binding takes a pathname and reads it synchronously during
        // construction. Keep the private file only until that constructor returns.
        let wav = NamedTempFile::new()?;
        let path = wav
            .path()
            .to_str()
            .ok_or("VoxLock needs a UTF-8 temporary path")?;
        if !sherpa_onnx::write(path, &self.samples, self.rate) {
            return Err("cannot prepare VoxLock reference WAV".into());
        }
        Ok(wav)
    }
}
