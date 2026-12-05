//! Options for the conversational PCM interfaces.
use std::fmt;

/// Options for the Gradium speech recognizer.
#[derive(Clone)]
pub struct GradiumSttConfig {
    /// Gradium credential, excluded from debug output.
    pub api_key: String,
    /// Gradium hosting region, `us` or `eu`.
    pub region: String,
    /// Gradium model alias.
    pub model_name: String,
    /// Optional recognition language.
    pub language: Option<String>,
    /// Amount of model lookahead in 80 ms frames.
    pub delay_in_frames: u32,
    /// Minimum predicted probability of inactivity over the next two seconds.
    pub vad_threshold: f64,
    /// Consecutive predictions above the threshold required to end a turn.
    pub vad_steps: u32,
}

impl GradiumSttConfig {
    /// Configure a recognizer with RoomKit Python's conversational VAD defaults.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            region: "us".into(),
            model_name: "default".into(),
            language: None,
            delay_in_frames: 7,
            vad_threshold: 0.9,
            vad_steps: 10,
        }
    }
}
impl fmt::Debug for GradiumSttConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GradiumSttConfig")
            .field("model_name", &self.model_name)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// Options for the Gradium speech synthesizer.
#[derive(Clone)]
pub struct GradiumTtsConfig {
    /// Gradium credential, excluded from debug output.
    pub api_key: String,
    /// Gradium hosting region, `us` or `eu`.
    pub region: String,
    /// Gradium model alias.
    pub model_name: String,
    /// Voice UID or the service's `default` voice.
    pub voice_id: String,
    /// PCM output format, such as `pcm_16000`.
    pub output_format: String,
}
impl GradiumTtsConfig {
    /// Configure synthesis for the 16 kHz local voice channel.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            region: "us".into(),
            model_name: "default".into(),
            voice_id: "default".into(),
            output_format: "pcm_16000".into(),
        }
    }
}
impl fmt::Debug for GradiumTtsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GradiumTtsConfig")
            .field("model_name", &self.model_name)
            .field("output_format", &self.output_format)
            .finish_non_exhaustive()
    }
}
