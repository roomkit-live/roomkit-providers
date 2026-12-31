//! Voice settings and the service's names for them.
use crate::Result;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Settings of a voice.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QwenAudioTTSConfig {
    /// `QwenCloud` API key, valid in one region.
    #[serde(skip)]
    pub api_key: String,
    /// `ap-southeast-1` or `cn-beijing`.
    pub region: String,
    /// Service root in place of the region's, for a gateway or a test peer.
    pub base_url: Option<String>,
    /// Synthesis model. Each voice belongs to one model.
    pub model: String,
    /// A voice of the service or the ID of a cloned one.
    pub voice: String,
    /// Language, dialect or accent to speak, such as `fr`, `en-gb` or
    /// `zh-yue`. `None` follows the text.
    pub language: Option<String>,
    /// Emotion, tone or style, in at most 100 characters.
    pub instructions: Option<String>,
    /// Mono PCM16 sample rate.
    pub sample_rate: u32,
    /// Speech rate, from 0.5 to 2.
    pub speed: f64,
    /// Voice pitch, from 0.5 to 2.
    pub pitch: f64,
    /// Volume, from 0 to 100.
    pub volume: u8,
    /// `prosody` for natural speech, or `similarity` to stay close to the
    /// recording a voice was cloned from. The service's own voices speak
    /// with `prosody` only.
    pub speech_mode: String,
    /// Let a language model decide how to read numbers and units. It delays
    /// the first audio.
    pub smart_normalization: bool,
    /// Longest silence of the service while it has text to speak, in seconds.
    pub timeout_s: f64,
    /// Budget for the connection, in seconds.
    pub connect_timeout_s: f64,
}

impl Default for QwenAudioTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            region: "ap-southeast-1".into(),
            base_url: None,
            model: "qwen-audio-4-tts".into(),
            voice: "longanhuan_v4".into(),
            language: None,
            instructions: None,
            sample_rate: 24000,
            speed: 1.,
            pitch: 1.,
            volume: 50,
            speech_mode: "prosody".into(),
            smart_normalization: true,
            timeout_s: 30.,
            connect_timeout_s: 10.,
        }
    }
}

impl std::fmt::Debug for QwenAudioTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenAudioTTSConfig")
            .field("region", &self.region)
            .field("model", &self.model)
            .field("voice", &self.voice)
            .finish_non_exhaustive()
    }
}

impl QwenAudioTTSConfig {
    /// Speak with Qwen Audio 4 in Singapore.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.model.trim().is_empty() || self.voice.trim().is_empty() {
            return Err("Qwen Audio requires a synthesis model and a voice".into());
        }
        if self.language.as_ref().is_some_and(|code| {
            code.is_empty() || !code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            return Err("invalid Qwen Audio speech language".into());
        }
        // The service cuts a longer text without a word.
        if self
            .instructions
            .as_ref()
            .is_some_and(|text| text.trim().is_empty() || text.chars().count() > 100)
        {
            return Err("Qwen Audio takes voice instructions of 1 to 100 characters".into());
        }
        if !matches!(
            self.sample_rate,
            8000 | 16000 | 22050 | 24000 | 44100 | 48000
        ) {
            return Err("unsupported Qwen Audio sample rate".into());
        }
        if ![self.speed, self.pitch]
            .iter()
            .all(|value| (0.5..=2.0).contains(value))
            || self.volume > 100
        {
            return Err(
                "Qwen Audio takes a speed and a pitch from 0.5 to 2 and a volume up to 100".into(),
            );
        }
        if !matches!(self.speech_mode.as_str(), "prosody" | "similarity") {
            return Err("Qwen Audio speech mode is prosody or similarity".into());
        }
        Ok(())
    }

    pub(super) fn parameters(&self, voice: &str) -> Value {
        let mut parameters = Map::from_iter(
            [
                ("text_type", json!("PlainText")),
                ("voice", json!(voice)),
                ("format", json!("pcm")),
                ("sample_rate", json!(self.sample_rate)),
                ("rate", json!(self.speed)),
                ("pitch", json!(self.pitch)),
                ("volume", json!(self.volume)),
                ("enable_llm_tn", json!(self.smart_normalization)),
            ]
            .map(|(name, value)| (name.to_owned(), value)),
        );
        if self.speech_mode != "prosody" {
            parameters.insert("speech_mode".into(), json!(self.speech_mode));
        }
        if let Some(language) = &self.language {
            let code = language.to_ascii_lowercase();
            parameters.insert("language_hints".into(), json!([code]));
        }
        if let Some(instructions) = &self.instructions {
            parameters.insert("instruction".into(), json!(instructions));
        }
        parameters.into()
    }
}
