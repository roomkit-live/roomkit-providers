//! Configuration of the ElevenLabs HTTP synthesis endpoints.
use serde_json::{Value, json};

/// Voice, model, formatting and continuity settings for standalone synthesis.
#[derive(Clone, serde::Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "matches the independent Python configuration options"
)]
pub struct ElevenLabsConfig {
    /// ElevenLabs credential. Excluded from diagnostic output.
    #[serde(skip)]
    pub api_key: String,
    /// Voice used when a call supplies none.
    pub voice_id: String,
    /// ElevenLabs synthesis model.
    pub model_id: String,
    /// Upstream audio format, e.g. `pcm_16000` or `mp3_44100_128`.
    pub output_format: String,
    /// Voice stability.
    pub stability: f64,
    /// Voice similarity boost.
    pub similarity_boost: f64,
    /// Expressiveness of the voice.
    pub style: f64,
    /// Apply the vendor's speaker boost.
    pub use_speaker_boost: bool,
    /// When enabled, use a model which renders inline expression tags.
    pub expressive: bool,
    /// Accept incremental text over one WebSocket per response.
    pub stream_input: bool,
    /// Allow earlier turns of the same voice to guide synthesis.
    pub use_context: bool,
    /// Optional latency level accepted by v2 model families.
    pub optimize_streaming_latency: Option<u8>,
}

impl std::fmt::Debug for ElevenLabsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElevenLabsConfig")
            .field("model_id", &self.model_id)
            .field("output_format", &self.output_format)
            .finish_non_exhaustive()
    }
}

impl ElevenLabsConfig {
    /// Configure a synthesizer with RoomKit Python's default voice, model and output format.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            voice_id: "21m00Tcm4TlvDq8ikWAM".into(),
            model_id: "eleven_v4_turbo".into(),
            output_format: "mp3_44100_128".into(),
            stability: 0.5,
            similarity_boost: 0.75,
            style: 0.0,
            use_speaker_boost: true,
            expressive: false,
            stream_input: false,
            use_context: true,
            optimize_streaming_latency: None,
        }
    }

    pub(super) fn model(&self) -> &str {
        if self.expressive
            && !self.model_id.starts_with("eleven_v3")
            && !self.model_id.starts_with("eleven_v4")
        {
            "eleven_v4_turbo"
        } else {
            &self.model_id
        }
    }

    pub(super) fn latency(&self) -> Option<u8> {
        self.optimize_streaming_latency.filter(|_| {
            [
                "eleven_multilingual_v2",
                "eleven_turbo_v2",
                "eleven_flash_v2",
            ]
            .iter()
            .any(|prefix| self.model().starts_with(prefix))
        })
    }

    pub(super) fn output_params(&self, url: &mut url::Url) {
        url.query_pairs_mut()
            .append_pair("output_format", &self.output_format);
        if let Some(level) = self.latency() {
            url.query_pairs_mut()
                .append_pair("optimize_streaming_latency", &level.to_string());
        }
    }

    pub(super) fn voice_settings(&self) -> Value {
        let mut settings = serde_json::Map::from_iter([
            ("stability".into(), self.stability.into()),
            ("similarity_boost".into(), self.similarity_boost.into()),
        ]);
        if !self.model().contains("v3") {
            settings.insert("style".into(), self.style.into());
            settings.insert("use_speaker_boost".into(), self.use_speaker_boost.into());
        }
        Value::Object(settings)
    }

    pub(super) fn body(&self, text: &str) -> Value {
        json!({"text":text, "model_id":self.model(), "voice_settings":self.voice_settings()})
    }

    pub(super) fn format(&self) -> (&'static str, &'static str, u32) {
        let mut parts = self.output_format.split('_');
        let (mime, format) = match parts.next() {
            Some("pcm") => ("audio/pcm", "pcm_s16le"),
            Some("wav") => ("audio/wav", "wav"),
            Some("alaw") => ("audio/alaw", "alaw"),
            Some("ulaw") => ("audio/basic", "ulaw"),
            Some("opus") => ("audio/ogg", "opus"),
            _ => ("audio/mpeg", "mp3"),
        };
        (
            mime,
            format,
            parts.next().and_then(|s| s.parse().ok()).unwrap_or(44100),
        )
    }
}
