//! Options for the conversational PCM interfaces.
use std::fmt;

/// Options for the Gradium speech recognizer.
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradiumSttConfig {
    /// Gradium credential, excluded from debug output.
    #[serde(skip)]
    pub api_key: String,
    /// Gradium hosting region, `us` or `eu`.
    pub region: String,
    /// Gradium model alias.
    pub model_name: String,
    /// Optional recognition language.
    pub language: Option<String>,
    /// The voice contract accepts decoded mono PCM16.
    pub input_format: String,
    /// Additional setup options. A per-call language takes precedence.
    pub json_config: Option<serde_json::Map<String, serde_json::Value>>,
    /// Real audio to collect before opening a stream, in milliseconds.
    pub connect_buffer_ms: u32,
    /// Amount of model lookahead in 80 ms frames.
    pub delay_in_frames: u32,
    /// Minimum predicted probability of inactivity over the next two seconds.
    pub vad_threshold: f64,
    /// Consecutive predictions above the threshold required to end a turn.
    pub vad_steps: u32,
    /// Maximum seconds to wait for setup, a response to audio, a flush or final output.
    pub timeout_s: f64,
}

impl GradiumSttConfig {
    /// Configure a recognizer for conversational turn-taking.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            region: "us".into(),
            model_name: "default".into(),
            language: None,
            input_format: "pcm".into(),
            json_config: None,
            connect_buffer_ms: 0,
            delay_in_frames: 7,
            vad_threshold: 0.5,
            vad_steps: 3,
            timeout_s: crate::wire::IO_TIMEOUT.as_secs_f64(),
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
