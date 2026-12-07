//! In-process CPU speaker diarization with NVIDIA's Nemotron 3 Sortformer.
mod multitalker;
pub use multitalker::ParakeetMultitalkerStt;
mod overlap;
mod profile;
use parakeet_rs::{
    ExecutionConfig,
    sortformer::{DiarizationConfig, Sortformer, StreamingProfile},
};
use roomkit::{
    ChannelError,
    voice::{
        AudioFrame,
        pipeline::{DiarizationProvider, DiarizationResult},
    },
};
use sherpa_onnx_sys as _;
use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

/// Local Nemotron 3 diarization with independent, arrival-ordered labels per stream.
pub struct NemotronDiarizationProvider {
    path: PathBuf,
    streams: Mutex<Streams>,
}

#[derive(Default)]
struct Streams {
    closed: bool,
    warm: Option<VoiceStream>,
    active: HashMap<String, Arc<Mutex<Option<VoiceStream>>>>,
}
struct VoiceStream {
    model: Sortformer,
    seen: [bool; 8],
    samples: Vec<f32>,
    processed_samples: u64,
    overlap: overlap::Overlap,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
impl fmt::Debug for NemotronDiarizationProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NemotronDiarizationProvider")
            .finish_non_exhaustive()
    }
}
impl NemotronDiarizationProvider {
    /// Load the Sortformer v3 ONNX export before opening the microphone.
    ///
    /// # Errors
    /// The file is missing or its model, output names or metadata are incompatible.
    pub fn new(model: impl AsRef<Path>) -> Result<Self, ChannelError> {
        let path = model.as_ref().to_owned();
        let warm = Some(VoiceStream::open(&path)?);
        Ok(Self {
            path,
            streams: Mutex::new(Streams {
                warm,
                ..Default::default()
            }),
        })
    }
    fn stream(&self, id: &str) -> Result<Arc<Mutex<Option<VoiceStream>>>, ChannelError> {
        let mut streams = lock(&self.streams);
        if streams.closed {
            return Err("Nemotron diarization is closed".into());
        }
        if let Some(s) = streams.active.get(id) {
            return Ok(Arc::clone(s));
        }
        let stream = Arc::new(Mutex::new(streams.warm.take()));
        streams.active.insert(id.to_owned(), Arc::clone(&stream));
        Ok(stream)
    }
}
impl VoiceStream {
    fn open(path: &Path) -> Result<Self, ChannelError> {
        let cpu = ExecutionConfig::default()
            .with_environment(roomkit_providers_ort::environment()?)
            .with_intra_threads(4)
            .with_inter_threads(1);
        let mut model = Sortformer::with_config(path, Some(cpu), DiarizationConfig::default())?;
        model.set_profile(StreamingProfile::very_low_latency())?;
        Ok(Self {
            model,
            seen: [false; 8],
            samples: Vec::with_capacity(WINDOW),
            processed_samples: 0,
            overlap: overlap::Overlap::default(),
        })
    }

    fn analyze(&mut self, frame: &AudioFrame) -> Result<Option<DiarizationResult>, ChannelError> {
        let ending = frame
            .metadata
            .get("vad_speech_end")
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        let mut activity = Activity::default();
        for bytes in frame.data.as_chunks::<2>().0 {
            self.samples
                .push(f32::from(i16::from_le_bytes(*bytes)) / 32768.0);
            if self.samples.len() == WINDOW {
                self.infer(&mut activity)?;
            }
        }
        if ending {
            if !self.samples.is_empty() {
                self.infer(&mut activity)?;
            }
            self.overlap.finish();
        }
        Ok(activity.verdict(&mut self.seen))
    }
    fn infer(&mut self, activity: &mut Activity) -> Result<(), ChannelError> {
        // The raw API evaluates every stride, including the last partial stride, and
        // preserves the model's speaker cache. Ignore centered-STFT padding at EOF.
        let sample_count = self.samples.len();
        let start = self.processed_samples;
        self.processed_samples += sample_count as u64;
        let output = self.model.diarize_chunk_raw(&self.samples);
        self.samples.clear();
        let output = output?;
        profile::report(&output, start, sample_count);
        let real_frames = sample_count.div_ceil(FRAME_SAMPLES);
        let report_overlap = overlap::enabled();
        for (index, row) in output
            .predictions
            .outer_iter()
            .take(real_frames.min(output.num_valid_frames))
            .enumerate()
        {
            if report_overlap {
                let offset = index * FRAME_SAMPLES;
                self.overlap.observe(
                    row.iter().copied(),
                    start + offset as u64,
                    start + (offset + FRAME_SAMPLES).min(sample_count) as u64,
                );
            }
            for ((frames, sum), &probability) in activity
                .frames
                .iter_mut()
                .zip(&mut activity.probability)
                .zip(row.iter())
            {
                if probability >= ACTIVE_THRESHOLD {
                    *frames += 1;
                    *sum += f64::from(probability);
                }
            }
        }
        Ok(())
    }
}

impl Drop for VoiceStream {
    fn drop(&mut self) {
        // A microphone can close mid-word, without a final VAD boundary.
        if overlap::enabled()
            && !self.samples.is_empty()
            && let Err(error) = self.infer(&mut Activity::default())
        {
            tracing::warn!(target: "roomkit_providers_nemotron::overlap", %error,
                "Could not analyze the final overlap window");
        }
    }
}

// Eight 80 ms model frames at 16 kHz.
const WINDOW: usize = 8 * 1280;
const FRAME_SAMPLES: usize = 160;
const ACTIVE_THRESHOLD: f32 = 0.5;

#[derive(Default)]
struct Activity {
    frames: [u32; 8],
    probability: [f64; 8],
}
impl Activity {
    fn verdict(&self, seen: &mut [bool; 8]) -> Option<DiarizationResult> {
        let (slot, &duration) = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .max_by_key(|(_, n)| *n)?;
        if duration == 0 {
            return None;
        }
        Some(DiarizationResult {
            speaker_id: Some(char::from(*b"ABCDEFGH".get(slot)?).to_string()),
            confidence: *self.probability.get(slot)? / f64::from(duration),
            is_new_speaker: !std::mem::replace(seen.get_mut(slot)?, true),
        })
    }
}

impl DiarizationProvider for NemotronDiarizationProvider {
    fn name(&self) -> &'static str {
        "Nemotron3Diarization"
    }
    fn process(
        &self,
        frame: &AudioFrame,
        stream: &str,
    ) -> Result<Option<DiarizationResult>, ChannelError> {
        if frame.sample_rate != 16_000
            || frame.channels != 1
            || frame.sample_width != 2
            || !frame.data.len().is_multiple_of(2)
        {
            return Err("Nemotron diarization expects mono PCM16 at 16 kHz".into());
        }
        let state = self.stream(stream)?;
        let mut stream = lock(&state);
        if stream.is_none() {
            *stream = Some(VoiceStream::open(&self.path)?);
        }
        stream
            .as_mut()
            .ok_or("missing Nemotron stream")?
            .analyze(frame)
    }
    fn reset(&self, stream: &str) {
        // An unfinished overlap window may run inference when its stream drops.
        // Release the registry lock first so other microphones can continue.
        let retired = lock(&self.streams).active.remove(stream);
        drop(retired);
    }
    fn close(&self) {
        let retired = std::mem::replace(
            &mut *lock(&self.streams),
            Streams {
                closed: true,
                ..Default::default()
            },
        );
        drop(retired);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speaker_activity_preserves_model_confidence_and_identity() {
        let mut activity = Activity::default();
        let mut seen = [false; 8];
        assert!(activity.verdict(&mut seen).is_none());
        activity.frames = [0, 2, 1, 0, 0, 0, 0, 0];
        activity.probability = [0.0, 1.5, 0.95, 0.0, 0.0, 0.0, 0.0, 0.0];
        let expected = DiarizationResult {
            speaker_id: Some("B".into()),
            confidence: 0.75,
            is_new_speaker: true,
        };
        assert_eq!(activity.verdict(&mut seen), Some(expected.clone()));
        assert_eq!(
            activity.verdict(&mut seen),
            Some(DiarizationResult {
                is_new_speaker: false,
                ..expected
            })
        );
    }
}
