//! Settings shared between the REST and WebSocket APIs.
use super::{Result, transcript};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Server-side turn detection. Configure either this or diarization.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoxtralTurnDetection {
    /// Probability that starts speech.
    pub start_threshold: f64,
    /// Tentative turn boundary, cancelled if speech resumes.
    pub eager_end_threshold: f64,
    /// Probability below which a turn may finish.
    pub end_threshold: f64,
    /// Minimum silence before a turn can finish.
    pub min_silence_ms: u32,
    /// Longest silence before ending a turn.
    pub end_timeout_ms: u32,
}
impl Default for VoxtralTurnDetection {
    fn default() -> Self {
        Self {
            start_threshold: 0.5,
            eager_end_threshold: 0.5,
            end_threshold: 0.33,
            min_silence_ms: 500,
            end_timeout_ms: 3000,
        }
    }
}
impl VoxtralTurnDetection {
    /// Faster preset for short exchanges.
    #[must_use]
    pub fn aggressive() -> Self {
        Self {
            eager_end_threshold: 0.4,
            min_silence_ms: 300,
            end_timeout_ms: 2500,
            ..Self::default()
        }
    }
    fn valid(&self) -> bool {
        1.0 >= self.start_threshold
            && self.start_threshold >= self.eager_end_threshold
            && self.eager_end_threshold > self.end_threshold
            && self.end_threshold >= 0.0
            && self.end_timeout_ms >= self.min_silence_ms
    }
}

/// File and streaming transcription settings.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoxtralSTTConfig {
    #[serde(skip)]
    pub(super) key: String,
    /// File model ID.
    pub model: String,
    /// Independently selectable streaming model ID.
    pub realtime_model: String,
    /// Single BCP-47 hint. Leave both language settings empty for auto detection.
    pub language: Option<String>,
    /// Two to five candidate languages. A per-call hint replaces these.
    pub languages: Vec<String>,
    /// Vocabulary hints for both endpoints.
    pub context_bias: Vec<String>,
    /// Realtime model delay, a multiple of 80 through 1200, or 2400 ms.
    pub streaming_delay_ms: u32,
    /// Disable this for speaker labels or a local VAD.
    pub turn_detection: Option<VoxtralTurnDetection>,
    /// Fallback wait for late words. Defaults to the streaming delay plus 100 ms.
    pub final_wait_ms: Option<u32>,
    /// Attribute turns to speakers.
    pub diarize: bool,
    /// Up to eight named WAV, FLAC, MP3 or Opus clips, 3 to 15 seconds each.
    #[serde(deserialize_with = "references")]
    pub speaker_references: BTreeMap<String, Vec<u8>>,
    /// End a speaker's turn after this many milliseconds without words.
    pub diarized_pause_ms: u32,
    /// Trusted API root without /v1.
    pub base_url: String,
    /// Trusted streaming endpoint, derived from the API root when absent.
    pub realtime_url: Option<String>,
    /// File request timeout in seconds.
    pub timeout: f64,
    /// File connection timeout in seconds.
    pub connect_timeout: f64,
    /// WebSocket connection and negotiation timeout in seconds.
    pub handshake_timeout_s: f64,
    /// Timeout after the last audio block in seconds.
    pub final_timeout_s: f64,
}

fn references<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, Vec<u8>>, D::Error> {
    BTreeMap::<String, String>::deserialize(d)?
        .into_iter()
        .map(|(name, encoded)| {
            STANDARD
                .decode(encoded)
                .map(|bytes| (name, bytes))
                .map_err(|_| serde::de::Error::custom("invalid voice clip"))
        })
        .collect()
}

impl std::fmt::Debug for VoxtralSTTConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxtralSTTConfig")
            .field("model", &self.model)
            .field("realtime_model", &self.realtime_model)
            .finish_non_exhaustive()
    }
}
impl Default for VoxtralSTTConfig {
    fn default() -> Self {
        Self {
            key: String::new(),
            model: "voxtral-mini-transcribe-3-1".into(),
            realtime_model: "voxtral-mini-transcribe-realtime-3-1".into(),
            language: None,
            languages: vec![],
            context_bias: vec![],
            streaming_delay_ms: 480,
            turn_detection: Some(VoxtralTurnDetection::default()),
            final_wait_ms: None,
            diarize: false,
            speaker_references: BTreeMap::new(),
            diarized_pause_ms: 1500,
            base_url: "https://api.mistral.ai".into(),
            realtime_url: None,
            timeout: 60.,
            connect_timeout: 5.,
            handshake_timeout_s: 10.,
            final_timeout_s: 10.,
        }
    }
}
impl VoxtralSTTConfig {
    /// Use the Mini models for file and realtime transcription.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            key: api_key.into(),
            ..Self::default()
        }
    }
    /// Attach credentials after deserializing non-secret settings.
    #[must_use]
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    // The -3 alias still selects 3.0, which has no flush_now command.
    pub(super) fn supports_flush(&self) -> bool {
        self.realtime_model == "voxtral-mini-transcribe-realtime-3-1"
    }

    pub(super) fn validate(&mut self) -> Result<()> {
        if self.model.trim().is_empty()
            || self.realtime_model.trim().is_empty()
            || !(self.streaming_delay_ms == 2400
                || ((80..=1200).contains(&self.streaming_delay_ms)
                    && (!self.supports_flush() || self.streaming_delay_ms.is_multiple_of(80))))
            || self.diarized_pause_ms == 0
            || self
                .turn_detection
                .as_ref()
                .is_some_and(|t| !t.valid() || self.diarize)
            || [
                self.timeout,
                self.connect_timeout,
                self.final_timeout_s,
                self.handshake_timeout_s,
            ]
            .iter()
            .any(|&s| !(1e-9..=f64::from(u32::MAX)).contains(&s))
        {
            return Err("invalid Voxtral transcription settings".into());
        }
        if self.speaker_references.len() > 8
            || (!self.speaker_references.is_empty() && !self.diarize)
        {
            return Err("Voxtral requires diarization for up to eight voice references".into());
        }
        for (name, clip) in &self.speaker_references {
            if clip.is_empty()
                || transcript::label(&Value::String(name.clone()))?.as_ref() != Some(name)
                || name.chars().all(char::is_numeric)
                || name.eq_ignore_ascii_case("speaker")
            {
                return Err("invalid Voxtral speaker name or reference clip".into());
            }
        }
        self.validate_languages()
    }

    fn validate_languages(&mut self) -> Result<()> {
        if let Some(hint) = self.language.as_mut() {
            *hint = code(hint)?;
        }
        if self.languages.is_empty() {
            return Ok(());
        }
        if self.language.is_some() || !(2..=5).contains(&self.languages.len()) {
            return Err("choose one language or two to five candidate languages".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for lang in &mut self.languages {
            *lang = code(lang)?;
            if matches!(lang.as_str(), "hi" | "ur" | "pa" | "mr" | "gu")
                || !seen.insert(lang.as_str())
            {
                return Err("invalid Voxtral candidate languages".into());
            }
        }
        Ok(())
    }

    pub(super) fn language(&self, hint: Option<&str>) -> Result<Option<String>> {
        hint.map(code)
            .transpose()
            .map(|v| v.or_else(|| self.language.clone()))
    }
    pub(super) fn clips(&self) -> BTreeMap<&str, String> {
        self.speaker_references
            .iter()
            .map(|(k, v)| (k.as_str(), STANDARD.encode(v)))
            .collect()
    }
}

fn code(input: &str) -> Result<String> {
    let lang = input
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if lang == "yue" || (lang.len() == 2 && lang.bytes().all(|b| b.is_ascii_alphabetic())) {
        Ok(lang)
    } else {
        Err("invalid Voxtral language".into())
    }
}
