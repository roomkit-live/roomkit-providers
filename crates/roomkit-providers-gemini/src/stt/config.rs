//! Configuration common to the two Python and Rust transcription clients.
use super::{Result, invalid};
use serde::Deserialize;
use std::time::Duration;

pub(super) fn validate(
    key: &str,
    model: &str,
    mode: &str,
    vocab: &[String],
    connect: f64,
    read: f64,
) -> Result<()> {
    if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(invalid("invalid Gemini API key"));
    }
    if model.trim().is_empty() || model.contains('/') {
        return Err(invalid("expected a Gemini model identifier"));
    }
    if !matches!(mode.to_ascii_lowercase().as_str(), "smart" | "verbatim") || vocab.len() > 1000 {
        return Err(invalid(
            "expected smart or verbatim and at most 1000 vocabulary terms",
        ));
    }
    for value in [read, connect] {
        if !(1e-9..=f64::from(u32::MAX)).contains(&value) {
            return Err(invalid("invalid Gemini timeout"));
        }
    }
    Ok(())
}

/// Bidirectional speech recognition without model-generated replies.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeminiTranscribeConfig {
    /// Developer API key.
    #[serde(skip)]
    pub api_key: String,
    /// Full Live endpoint, also useful for testing against a loopback server.
    pub base_url: String,
    /// Live transcription model ID.
    pub model: String,
    /// Language hints. Empty enables automatic detection.
    pub language_codes: Vec<String>,
    /// Domain-specific spellings.
    pub custom_vocabulary: Vec<String>,
    /// VERBATIM or SMART.
    pub mode: String,
    /// Socket operation timeout in seconds.
    pub timeout: f64,
    /// Connection timeout in seconds.
    pub connect_timeout: f64,
}
impl Default for GeminiTranscribeConfig {
    fn default() -> Self {
        Self {api_key:String::new(),base_url:"wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent".into(),model:"gemini-3.5-transcribe-live".into(),language_codes:vec![],custom_vocabulary:vec![],mode:"VERBATIM".into(),timeout:60.,connect_timeout:5.}
    }
}
impl GeminiTranscribeConfig {
    /// Set an API key or a short-lived token, and keep automatic language
    /// detection.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }
    pub(super) fn budget(&self) -> Duration {
        Duration::from_secs_f64(self.timeout)
    }
}

/// Transcribe a recording using either a dedicated recognizer or a prompted model.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeminiSTTConfig {
    /// Developer API key.
    #[serde(skip)]
    pub api_key: String,
    /// Versioned Developer API URL.
    pub base_url: String,
    /// Model ID.
    pub model: String,
    /// Language hint.
    pub language: Option<String>,
    /// Distinguish speakers.
    pub diarize: bool,
    /// Additional instructions for a prompted model.
    pub prompt: Option<String>,
    /// Request timeout in seconds.
    pub timeout: f64,
    /// Socket connection timeout in seconds.
    pub connect_timeout: f64,
    /// Use the Files API for paths exceeding this size.
    pub max_inline_bytes: usize,
    /// verbatim or smart.
    pub mode: String,
    /// Domain-specific spellings.
    pub custom_vocabulary: Vec<String>,
    /// Ask dedicated recognizers for word offsets.
    pub word_timestamps: bool,
    /// Include speaker turns on the common STT result.
    pub speaker_segments: bool,
}
impl Default for GeminiSTTConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: crate::endpoint::DEVELOPER_API.into(),
            model: "gemini-3.8-flash".into(),
            language: None,
            diarize: true,
            prompt: None,
            timeout: 600.,
            connect_timeout: 5.,
            max_inline_bytes: 15 * 1024 * 1024,
            mode: "verbatim".into(),
            custom_vocabulary: vec![],
            word_timestamps: true,
            speaker_segments: false,
        }
    }
}
impl GeminiSTTConfig {
    /// Set credentials and use the default multimodal model.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }
    pub(super) fn dedicated(&self) -> bool {
        self.model.contains("-transcribe")
    }
    pub(super) fn check(&self) -> Result<()> {
        validate(
            &self.api_key,
            &self.model,
            &self.mode,
            &self.custom_vocabulary,
            self.connect_timeout,
            self.timeout,
        )?;
        if self.max_inline_bytes == 0
            || self.language.as_ref().is_some_and(|l| l.trim().is_empty())
            || self.model.contains("transcribe-live")
            || self.model.ends_with("-live")
        {
            return Err(invalid("invalid Gemini recording settings"));
        }
        if self.speaker_segments && !self.diarize {
            return Err(invalid("speaker_segments needs diarize"));
        }
        let smart = self.mode.eq_ignore_ascii_case("smart");
        if !self.dedicated() {
            if smart {
                return Err(invalid("smart mode needs a dedicated recognizer"));
            }
            return Ok(());
        }
        if self.prompt.as_ref().is_some_and(|p| !p.is_empty())
            || (self.diarize && !self.word_timestamps)
        {
            return Err(invalid(
                "the recognizer takes no prompt and diarization requires word timestamps",
            ));
        }
        if (smart || !self.custom_vocabulary.is_empty()) && self.word_timestamps {
            return Err(invalid(
                "smart mode and vocabulary require disabling word timestamps and diarization",
            ));
        }
        if !self.custom_vocabulary.is_empty() && self.language.is_none() {
            return Err(invalid("custom vocabulary requires language"));
        }
        Ok(())
    }
}
