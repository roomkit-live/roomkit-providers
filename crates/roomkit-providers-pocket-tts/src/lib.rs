//! Kyutai Pocket TTS running in process from a local sherpa-compatible export.
mod punctuation;
use punctuation::Punctuation;
use roomkit::ChannelError;
use roomkit_providers_sherpa_onnx::tts::{
    GenerationConfig, OfflineTtsModelConfig, OfflineTtsPocketModelConfig,
};
use roomkit_providers_sherpa_onnx::tts::{SherpaOnnxTtsProvider, SpeechModel, file};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// A locally loaded Pocket TTS model, with named reference voices.
pub type PocketTtsProvider = SherpaOnnxTtsProvider<PocketTtsConfig>;

#[derive(Debug, Deserialize)]
struct Files {
    lm_main: PathBuf,
    lm_flow: PathBuf,
    encoder: PathBuf,
    decoder: PathBuf,
    text_conditioner: PathBuf,
    vocab_json: PathBuf,
    token_scores_json: PathBuf,
}
#[derive(Debug, Deserialize)]
struct Export {
    language: String,
    files: Files,
    sample_rate: u32,
    #[serde(default)]
    text: Punctuation,
    voices: BTreeMap<String, PathBuf>,
    default_temperature: f32,
    eos_threshold: f32,
}
/// Model and voice files selected by the export's pocket.json manifest.
#[derive(Debug)]
pub struct PocketTtsConfig {
    directory: PathBuf,
    export: Export,
    voice: String,
    references: BTreeMap<String, Vec<f32>>,
}
impl PocketTtsConfig {
    /// Load the export's voice recordings once. Model weights load at warmup.
    /// # Errors
    /// The manifest, selected voice, or 24 kHz reference WAV is missing or invalid.
    pub fn from_directory(dir: &Path, voice: &str) -> Result<Self, ChannelError> {
        let manifest = dir.join("pocket.json");
        let data =
            fs::read(&manifest).map_err(|e| format!("cannot read {}: {e}", manifest.display()))?;
        let export: Export = serde_json::from_slice(&data)?;
        if export.sample_rate != 24_000 {
            return Err("Pocket TTS requires a 24 kHz export".into());
        }
        if !export.voices.contains_key(voice) {
            return Err(format!("unknown Pocket TTS voice '{voice}'").into());
        }
        let mut references = BTreeMap::new();
        for (name, path) in &export.voices {
            let path = file(&dir.join(path))?;
            references.insert(name.clone(), reference(&path)?);
        }
        Ok(Self {
            directory: dir.into(),
            export,
            voice: voice.into(),
            references,
        })
    }
}
impl SpeechModel for PocketTtsConfig {
    fn name(&self) -> &'static str {
        "PocketTTS"
    }
    fn default_voice(&self) -> String {
        self.voice.clone()
    }
    fn validate_voice(&self, voice: &str) -> Result<(), ChannelError> {
        if self.references.contains_key(voice) {
            Ok(())
        } else {
            Err(format!("unknown Pocket TTS voice '{voice}'").into())
        }
    }
    fn native(&self) -> Result<OfflineTtsModelConfig, ChannelError> {
        let paths = &self.export.files;
        let asset = |p: &Path| file(&self.directory.join(p)).map(Some);
        Ok(OfflineTtsModelConfig {
            pocket: OfflineTtsPocketModelConfig {
                lm_main: asset(&paths.lm_main)?,
                lm_flow: asset(&paths.lm_flow)?,
                encoder: asset(&paths.encoder)?,
                decoder: asset(&paths.decoder)?,
                text_conditioner: asset(&paths.text_conditioner)?,
                vocab_json: asset(&paths.vocab_json)?,
                token_scores_json: asset(&paths.token_scores_json)?,
                voice_embedding_cache_capacity: i32::try_from(self.references.len())?,
            },
            num_threads: 2,
            provider: Some("cpu".into()),
            ..Default::default()
        })
    }
    fn request(
        &self,
        text: String,
        voice: &str,
        _speakers: i32,
    ) -> Result<(String, GenerationConfig), ChannelError> {
        let reference = self
            .references
            .get(voice)
            .ok_or_else(|| format!("unknown Pocket TTS voice '{voice}'"))?;
        if text.contains('\0') {
            return Err("Pocket TTS input contains NUL".into());
        }
        let text = if self.export.language == "french" {
            roomkit_providers_sherpa_onnx::tts::spoken_numbers(&text)
        } else {
            text
        };
        let text = self.export.text.apply(text);
        if text.contains('\0') {
            return Err("Pocket TTS replacement contains NUL".into());
        }
        let extra = [
            (
                "temperature".into(),
                serde_json::json!(self.export.default_temperature),
            ),
            (
                "eos_threshold".into(),
                serde_json::json!(self.export.eos_threshold),
            ),
        ]
        .into_iter()
        .collect();
        Ok((
            text,
            GenerationConfig {
                reference_audio: Some(reference.clone()),
                reference_sample_rate: 24_000,
                extra: Some(extra),
                ..Default::default()
            },
        ))
    }
}

fn reference(path: &str) -> Result<Vec<f32>, ChannelError> {
    use hound::{SampleFormat, WavReader};
    let mut input = WavReader::open(path)?;
    let spec = input.spec();
    if spec.channels != 1 || spec.sample_rate != 24_000 || input.duration() == 0 {
        return Err("Pocket references must be nonempty mono 24 kHz WAV files".into());
    }
    let samples = match spec.sample_format {
        SampleFormat::Float => input.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        SampleFormat::Int => {
            let scale = 2_f32.powi(i32::from(spec.bits_per_sample) - 1);
            #[expect(
                clippy::cast_precision_loss,
                reason = "PCM input is normalized to f32 for inference"
            )]
            input
                .samples::<i32>()
                .map(|r| r.map(|n| n as f32 / scale))
                .collect::<Result<Vec<_>, _>>()?
        }
    };
    if !samples.iter().all(|s| s.is_finite()) {
        return Err("non-finite Pocket reference".into());
    }
    Ok(samples)
}
