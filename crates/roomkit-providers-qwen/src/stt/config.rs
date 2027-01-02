//! Recognition settings, and how each of the two services names them.
use crate::Result;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The languages a stream names correctly.
const LABELLED: [&str; 6] = ["en", "es", "ja", "ko", "pt", "zh"];

/// Settings shared by live streams and recordings.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is an independent switch of the service"
)]
pub struct QwenAudioSTTConfig {
    /// `QwenCloud` API key, valid in one region.
    #[serde(skip)]
    pub api_key: String,
    /// `ap-southeast-1` or `cn-beijing`. Recordings also run in `eu-central-1`.
    pub region: String,
    /// Service root in place of the region's, for a gateway or a test peer.
    pub base_url: Option<String>,
    /// Model for recordings.
    pub model: String,
    /// Model for live streams.
    pub streaming_model: String,
    /// Languages to expect. Empty for automatic detection. A stream returns
    /// interim text in Chinese, English, Japanese, Korean, Portuguese,
    /// Spanish and Indonesian. With any other language, French included, only
    /// complete sentences arrive. Results name their language only when each
    /// hint is one of the first six of these.
    pub language_hints: Vec<String>,
    /// Words to favor, each with a weight from 1 to 5, or 50 for the most
    /// important ones.
    pub vocabulary: BTreeMap<String, u8>,
    /// Background that helps to recognize names and terms, at most 400 characters.
    pub context: Option<String>,
    /// The speaker is close to the microphone, as on the phone or with a headset.
    pub near_field: bool,
    /// Silence that ends a sentence in a stream, from 200 to 6000 ms.
    pub max_sentence_silence_ms: u32,
    /// Send the text of a sentence while it is being spoken.
    pub interim_results: bool,
    /// From -1, where more noise passes for speech, to 1, where more speech
    /// passes for noise.
    pub speech_noise_threshold: Option<f64>,
    /// Remove hesitations and repetitions from the sentences of a stream.
    pub remove_disfluencies: bool,
    /// Name the speaker of each sentence. The service opens this to every
    /// account for recordings, and by invitation for streams.
    pub diarize: bool,
    /// Longest silence of the service while it transcribes a recording, in seconds.
    pub timeout_s: f64,
    /// Budget for the connection, in seconds.
    pub connect_timeout_s: f64,
}

impl Default for QwenAudioSTTConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            region: "ap-southeast-1".into(),
            base_url: None,
            model: "qwen-audio-4-asr".into(),
            streaming_model: "qwen-audio-4-asr-streaming".into(),
            language_hints: Vec::new(),
            vocabulary: BTreeMap::new(),
            context: None,
            near_field: false,
            max_sentence_silence_ms: 800,
            interim_results: true,
            speech_noise_threshold: None,
            remove_disfluencies: false,
            diarize: false,
            timeout_s: 60.,
            connect_timeout_s: 10.,
        }
    }
}

impl std::fmt::Debug for QwenAudioSTTConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenAudioSTTConfig")
            .field("region", &self.region)
            .field("model", &self.model)
            .field("streaming_model", &self.streaming_model)
            .finish_non_exhaustive()
    }
}

impl QwenAudioSTTConfig {
    /// Recognize any language with the Qwen Audio 4 models in Singapore.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.model.trim().is_empty() || self.streaming_model.trim().is_empty() {
            return Err("Qwen Audio requires a recognition model".into());
        }
        if self.vocabulary.len() > 2000
            || self.vocabulary.values().filter(|w| **w == 50).count() > 50
            || self
                .vocabulary
                .iter()
                .any(|(word, weight)| word.trim().is_empty() || !matches!(weight, 1..=5 | 50))
        {
            return Err(
                "Qwen Audio takes up to 2000 words weighted 1 to 5, or 50 for at most 50 of them"
                    .into(),
            );
        }
        if self
            .context
            .as_ref()
            .is_some_and(|text| text.trim().is_empty() || text.chars().count() > 400)
        {
            return Err("Qwen Audio takes a context of 1 to 400 characters".into());
        }
        if !(200..=6000).contains(&self.max_sentence_silence_ms) {
            return Err("Qwen Audio ends a sentence after 200 to 6000 ms of silence".into());
        }
        if self
            .speech_noise_threshold
            .is_some_and(|n| !(-1.0..=1.0).contains(&n))
        {
            return Err("Qwen Audio requires a noise threshold from -1 to 1".into());
        }
        if self.diarize && self.remove_disfluencies {
            return Err("Qwen Audio cannot both name speakers and remove disfluencies".into());
        }
        self.languages(None).map(drop)
    }

    /// The service's codes for one call: the primary subtag, as in `fr` for `fr-CA`.
    fn languages(&self, call: Option<&str>) -> Result<Vec<String>> {
        let one = call.map(str::to_owned);
        let tags = one
            .as_ref()
            .map_or(&*self.language_hints, std::slice::from_ref);
        let mut codes = Vec::new();
        for tag in tags {
            let primary = tag.split(['-', '_']).next().unwrap_or_default();
            let code = match primary.trim().to_ascii_lowercase() {
                auto if auto == "auto" || auto == "und" => continue,
                // The service keeps the older code for Filipino.
                code if code == "fil" => "tl".to_owned(),
                code => code,
            };
            if !(2..=3).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(super::QwenAudioInputError("invalid Qwen Audio language code").into());
            }
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        Ok(codes)
    }

    /// Whether a stream's language label can be believed. The service calls
    /// French English or Spanish, whatever the hints, and Italian Spanish.
    pub(super) fn labelled(&self, language: Option<&str>) -> bool {
        self.languages(language).is_ok_and(|declared| {
            !declared.is_empty() && declared.iter().all(|code| LABELLED.contains(&&**code))
        })
    }

    fn shared(&self, language: Option<&str>) -> Result<Map<String, Value>> {
        let mut parameters = Map::new();
        let languages = self.languages(language)?;
        if !languages.is_empty() {
            parameters.insert("language_hints".into(), json!(languages));
        }
        if !self.vocabulary.is_empty() {
            parameters.insert("vocabulary".into(), json!(self.vocabulary));
        }
        Ok(parameters)
    }

    pub(super) fn streaming(&self, rate: u32, language: Option<&str>) -> Result<Value> {
        let mut parameters = self.shared(language)?;
        let vad = if self.near_field {
            "near_meeting_16k"
        } else {
            "far_field_meeting_16k"
        };
        for (name, value) in [
            ("format", json!("pcm")),
            ("sample_rate", json!(rate)),
            ("vad_model", json!(vad)),
            ("max_sentence_silence", json!(self.max_sentence_silence_ms)),
            ("intermediate_result_enabled", json!(self.interim_results)),
            // The service closes a silent stream otherwise, and a caller can
            // listen to the assistant for a while.
            ("heartbeat", json!(true)),
        ] {
            parameters.insert(name.into(), value);
        }
        if let Some(threshold) = self.speech_noise_threshold {
            parameters.insert("speech_noise_threshold".into(), json!(threshold));
        }
        for (name, enabled) in [
            ("disfluency_removal_enabled", self.remove_disfluencies),
            ("speaker_diarization_enabled", self.diarize),
        ] {
            if enabled {
                parameters.insert(name.into(), json!(true));
            }
        }
        Ok(parameters.into())
    }

    pub(super) fn recording(&self, format: &str, language: Option<&str>) -> Result<Value> {
        let mut parameters = self.shared(language)?;
        parameters.insert("format".into(), json!(format));
        let scene = if self.near_field {
            "near_field"
        } else {
            "far_field"
        };
        parameters.insert("acoustic_scene".into(), json!(scene));
        if self.diarize {
            parameters.insert("diarization_enabled".into(), json!(true));
        }
        Ok(parameters.into())
    }

    /// The background text, as something the user said before.
    pub(super) fn context_message(&self) -> Option<Value> {
        self.context
            .as_ref()
            .map(|text| json!({"role": "user", "content": [{"type": "input_text", "text": text}]}))
    }
}
