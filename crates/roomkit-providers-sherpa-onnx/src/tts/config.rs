//! File-based configuration for the SDK's three offline model families.
use super::{SpeechModel, file};
use roomkit::ChannelError;
use serde::Deserialize;
use sherpa_onnx::{GenerationConfig, OfflineTtsModelConfig};
use std::path::Path;

/// A local VITS, Kokoro or Kitten export.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SherpaOnnxTtsConfig {
    /// ONNX graph.
    pub model: String,
    /// Token table.
    pub tokens: String,
    /// Legacy export asset directory. Sherpa 2.x no longer runs eSpeak.
    pub data_dir: String,
    /// Optional comma-separated pronunciation dictionaries.
    pub lexicon: String,
    /// Default speaker index.
    pub speaker_id: i32,
    /// Speaking rate multiplier.
    pub speed: f32,
    /// Rate for an empty turn before model loading.
    pub sample_rate: u32,
    /// Number of inference threads.
    pub num_threads: i32,
    /// ONNX execution provider.
    pub provider: String,
    /// vits, kokoro or kitten.
    pub model_type: String,
    /// Speaker embeddings for Kokoro and Kitten.
    pub voices: String,
    /// Language hint for Kokoro.
    pub lang: String,
    /// Speaker names in model order.
    pub voice_names: Vec<String>,
}
impl Default for SherpaOnnxTtsConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            tokens: String::new(),
            data_dir: String::new(),
            lexicon: String::new(),
            speaker_id: 0,
            speed: 1.,
            sample_rate: 22050,
            num_threads: 2,
            provider: "cpu".into(),
            model_type: "vits".into(),
            voices: String::new(),
            lang: String::new(),
            voice_names: vec![],
        }
    }
}
impl SherpaOnnxTtsConfig {
    /// # Errors
    /// An override must be a configured name or nonnegative speaker index.
    pub fn speaker_id_for(&self, voice: Option<&str>) -> Result<i32, ChannelError> {
        let Some(name) = voice else {
            return Ok(self.speaker_id);
        };
        if let Some(id) = self.voice_names.iter().position(|n| n == name) {
            return Ok(i32::try_from(id)?);
        }
        name.parse::<i32>()
            .ok()
            .filter(|i| *i >= 0)
            .ok_or_else(|| "unknown Sherpa voice".into())
    }
}
fn optional(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

impl SpeechModel for SherpaOnnxTtsConfig {
    fn passages(&self, text: &str) -> Vec<String> {
        super::passages::split(text)
    }
    fn name(&self) -> &'static str {
        "SherpaOnnxTTS"
    }
    fn default_voice(&self) -> String {
        usize::try_from(self.speaker_id)
            .ok()
            .and_then(|id| self.voice_names.get(id))
            .cloned()
            .unwrap_or_else(|| self.speaker_id.to_string())
    }
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    fn validate_voice(&self, voice: &str) -> Result<(), ChannelError> {
        self.speaker_id_for(Some(voice)).map(drop)
    }
    fn native(&self) -> Result<OfflineTtsModelConfig, ChannelError> {
        if self.speaker_id < 0
            || self.num_threads < 1
            || self.sample_rate == 0
            || !self.speed.is_finite()
            || self.speed <= 0.
            || self.provider.is_empty()
        {
            return Err("invalid Sherpa synthesis settings".into());
        }
        let mut config = OfflineTtsModelConfig {
            num_threads: self.num_threads,
            provider: Some(self.provider.clone()),
            ..Default::default()
        };
        let model = Some(file(Path::new(&self.model))?);
        let tokens = Some(file(Path::new(&self.tokens))?);
        for path in self.lexicon.split(',').filter(|s| !s.is_empty()) {
            file(Path::new(path))?;
        }
        match self.model_type.as_str() {
            "kokoro" => {
                config.kokoro.model = model;
                config.kokoro.tokens = tokens;
                config.kokoro.voices = Some(file(Path::new(&self.voices))?);
                config.kokoro.lexicon = optional(&self.lexicon);
                config.kokoro.lang = optional(&self.lang);
                config.kokoro.data_dir = optional(&self.data_dir);
            }
            "kitten" => {
                config.kitten.model = model;
                config.kitten.tokens = tokens;
                config.kitten.voices = Some(file(Path::new(&self.voices))?);
                config.kitten.lexicon = optional(&self.lexicon);
                config.kitten.data_dir = optional(&self.data_dir);
            }
            "vits" => {
                config.vits.model = model;
                config.vits.tokens = tokens;
                config.vits.lexicon = optional(&self.lexicon);
                config.vits.data_dir = optional(&self.data_dir);
            }
            _ => return Err("unsupported Sherpa synthesis model".into()),
        }
        Ok(config)
    }
    fn request(
        &self,
        text: String,
        voice: &str,
        speakers: i32,
    ) -> Result<(String, GenerationConfig), ChannelError> {
        let sid = self.speaker_id_for(Some(voice))?;
        if (speakers > 0 && sid >= speakers) || text.contains('\0') {
            return Err("invalid speaker or text for Sherpa synthesis".into());
        }
        Ok((
            text,
            GenerationConfig {
                sid,
                speed: self.speed,
                ..Default::default()
            },
        ))
    }
}
