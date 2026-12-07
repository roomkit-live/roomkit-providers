//! Speaker-conditioned ASR over complete audio and consecutive VAD passages.
use super::lock;
use parakeet_rs::{
    ExecutionConfig, MultitalkerTDT,
    sortformer::{DiarizationConfig, Sortformer},
};
use roomkit::{
    ChannelError,
    voice::{SpeakerSegment, SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Local Parakeet Multitalker TDT decoder with a separate Sortformer history per binding.
pub struct ParakeetMultitalkerStt {
    decoder: Arc<Mutex<MultitalkerTDT>>,
    diarizer_path: PathBuf,
}

impl std::fmt::Debug for ParakeetMultitalkerStt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParakeetMultitalkerStt")
            .field("diarizer_path", &self.diarizer_path)
            .finish_non_exhaustive()
    }
}

fn cpu() -> Result<ExecutionConfig, ChannelError> {
    Ok(ExecutionConfig::default()
        .with_environment(roomkit_providers_ort::environment()?)
        .with_intra_threads(4)
        .with_inter_threads(1))
}

impl ParakeetMultitalkerStt {
    /// Open a compatible speaker-conditioned TDT export and its Sortformer ONNX model.
    ///
    /// # Errors
    /// A model cannot be read or initialized.
    pub fn new(
        model_dir: impl AsRef<Path>,
        diarizer_path: impl AsRef<Path>,
    ) -> Result<Self, ChannelError> {
        let path = diarizer_path.as_ref();
        let decoder = MultitalkerTDT::from_pretrained(model_dir, path, Some(cpu()?))?;
        Ok(Self {
            decoder: Arc::new(Mutex::new(decoder)),
            diarizer_path: path.into(),
        })
    }
}

impl SttProvider for ParakeetMultitalkerStt {
    fn supports_diarization(&self) -> bool {
        true
    }
    fn supports_segmented_diarization(&self) -> bool {
        true
    }
    fn open_diarization_session(&self) -> Result<Arc<dyn SttProvider>, ChannelError> {
        Ok(Arc::new(PassageRecognizer {
            decoder: Arc::clone(&self.decoder),
            history: Arc::new(Mutex::new(None)),
            path: self.diarizer_path.clone(),
        }))
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        _: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        let decoder = Arc::clone(&self.decoder);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let samples = pcm(audio)?;
                let utterances = lock(&decoder).transcribe(&samples, 16_000, 1)?;
                result(utterances, true)
            })
            .await?
        })
    }
}

struct PassageRecognizer {
    decoder: Arc<Mutex<MultitalkerTDT>>,
    history: Arc<Mutex<Option<Sortformer>>>,
    path: PathBuf,
}
impl SttProvider for PassageRecognizer {
    fn supports_diarization(&self) -> bool {
        true
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        _: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        let decoder = Arc::clone(&self.decoder);
        let history = Arc::clone(&self.history);
        let path = self.path.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let samples = pcm(audio)?;
                let mut state = lock(&history);
                let diarizer = match state.as_mut() {
                    Some(model) => model,
                    None => state.insert(Sortformer::with_config(
                        path,
                        Some(cpu()?),
                        DiarizationConfig::default(),
                    )?),
                };
                let segments = diarizer.diarize_chunk(&samples)?;
                let utterances = lock(&decoder).transcribe_with_segments(&samples, &segments)?;
                result(utterances, false)
            })
            .await?
        })
    }
}

fn pcm(audio: SttAudio) -> Result<Vec<f32>, ChannelError> {
    let data = match audio {
        SttAudio::Frame(f) if (f.sample_rate, f.channels, f.sample_width) == (16_000, 1, 2) => {
            f.data
        }
        SttAudio::Chunk(c)
            if (c.sample_rate, c.channels) == (16_000, 1)
                && matches!(c.format.as_str(), "pcm_s16le" | "pcm") =>
        {
            c.data
        }
        SttAudio::Content(_) | SttAudio::Chunk(_) | SttAudio::Frame(_) => {
            return Err("Parakeet Multitalker TDT expects mono PCM16 at 16 kHz".into());
        }
    };
    let (samples, tail) = data.as_chunks::<2>();
    if !tail.is_empty() {
        return Err("incomplete PCM16 sample".into());
    }
    Ok(samples
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect())
}

fn result(
    turns: Vec<parakeet_rs::SpeakerUtterance>,
    file_times: bool,
) -> Result<TranscriptionResult, ChannelError> {
    let mut result = TranscriptionResult::new("");
    for t in turns {
        if t.text.trim().is_empty() {
            continue;
        }
        let label = ('A'..='H')
            .nth(t.speaker_id)
            .ok_or("unexpected Nemotron speaker index")?;
        let mut segment = SpeakerSegment::new(Some(label.to_string()), t.text);
        // Passage offsets omit VAD gaps and cannot be reported as session times.
        if file_times {
            segment.start_ms = Some(i64::try_from(
                std::time::Duration::try_from_secs_f32(t.start)?.as_millis(),
            )?);
            segment.end_ms = Some(i64::try_from(
                std::time::Duration::try_from_secs_f32(t.end)?.as_millis(),
            )?);
        }
        if !result.text.is_empty() {
            result.text.push(' ');
        }
        result.text.push_str(&segment.text);
        result.segments.push(segment);
    }
    Ok(result)
}
