//! Configuration shared by complete and streaming recognition.
use url::Url;

/// The endpointing delay in milliseconds, or Deepgram's explicit boolean switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(untagged)]
pub enum Endpointing {
    /// Enable or disable endpointing.
    Enabled(bool),
    /// Silence after which the server may finalize a phrase.
    Milliseconds(u64),
}

/// Speech recognition options, with the same defaults as RoomKit's Python provider.
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirror the independent Deepgram options of the Python API"
)]
pub struct DeepgramConfig {
    /// Deepgram credential, excluded from diagnostic output.
    #[serde(skip)]
    pub api_key: String,
    /// Recognition model.
    pub model: String,
    /// Default recognition language.
    #[serde(deserialize_with = "nullable")]
    pub language: String,
    /// Optional model version.
    pub version: Option<String>,
    /// Add punctuation.
    pub punctuate: bool,
    /// Apply smart formatting.
    pub smart_format: bool,
    /// Format numbers as numerals.
    pub numerals: bool,
    /// Enable dictation commands.
    pub dictation: bool,
    /// Filter profanity.
    pub profanity_filter: bool,
    /// Requested redactions.
    #[serde(deserialize_with = "nullable")]
    pub redact: Vec<String>,
    /// Requested replacements.
    #[serde(deserialize_with = "nullable")]
    pub replace: Vec<String>,
    /// Detect entities.
    pub detect_entities: bool,
    /// Include word-level speaker labels.
    pub diarize: bool,
    /// Return attributed speaker segments using this diarization model.
    pub diarize_model: Option<String>,
    /// Include filler words in prerecorded transcripts.
    pub filler_words: bool,
    /// Transcribe multiple channels.
    pub multichannel: bool,
    /// Keyword boosts.
    pub keywords: Vec<String>,
    /// Key terms.
    pub keyterm: Vec<String>,
    /// Search terms.
    pub search: Vec<String>,
    /// Request interim results from Nova. Flux always streams turn updates.
    pub interim_results: bool,
    /// Nova silence-based endpointing mode.
    pub endpointing: Endpointing,
    /// Flux confidence threshold for ending a turn (0.5 to 1.0, service default 0.7).
    pub eot_threshold: Option<f64>,
    /// Flux maximum silence before ending a turn (500 to 60000 ms, service default 5000).
    pub eot_timeout_ms: Option<u64>,
    /// Nova server utterance-end interval.
    pub utterance_end_ms: Option<u64>,
    /// Request voice activity events.
    pub vad_events: bool,
    /// Request tag.
    pub tag: Option<String>,
    /// Extra vendor options.
    pub extra: Vec<String>,
    /// Opt out of the model improvement program.
    pub mip_opt_out: bool,
}

impl std::fmt::Debug for DeepgramConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramConfig")
            .field("model", &self.model)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl DeepgramConfig {
    /// Configure the provider with a Deepgram API key.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "nova-2".into(),
            language: "en".into(),
            version: None,
            punctuate: true,
            smart_format: true,
            numerals: false,
            dictation: false,
            profanity_filter: false,
            redact: Vec::new(),
            replace: Vec::new(),
            detect_entities: false,
            diarize: false,
            diarize_model: None,
            filler_words: false,
            multichannel: false,
            keywords: Vec::new(),
            keyterm: Vec::new(),
            search: Vec::new(),
            interim_results: true,
            endpointing: Endpointing::Milliseconds(300),
            eot_threshold: None,
            eot_timeout_ms: None,
            utterance_end_ms: None,
            vad_events: true,
            tag: None,
            extra: Vec::new(),
            mip_opt_out: false,
        }
    }

    /// Whether this model uses the turn-based Flux streaming API.
    pub fn is_flux(&self) -> bool {
        matches!(self.flux_family(), "flux-general-en" | "flux-general-multi")
    }

    // Keep the version in the request. Only strip documented pins for routing.
    pub(crate) fn flux_family(&self) -> &str {
        self.model
            .strip_suffix("-v1.0")
            .or_else(|| self.model.strip_suffix("-v1.5"))
            .unwrap_or(&self.model)
    }

    pub(crate) fn url(&self, base: &Url, language: Option<&str>) -> Url {
        let mut url = base.clone();
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("model", &self.model)
            .append_pair(
                "language",
                language.filter(|v| !v.is_empty()).unwrap_or(&self.language),
            )
            .append_pair("smart_format", flag(self.smart_format))
            .append_pair("punctuate", flag(self.punctuate));
        if let Some(model) = &self.diarize_model {
            pairs.append_pair("diarize_model", model);
        }
        if self.mip_opt_out {
            pairs.append_pair("mip_opt_out", "true");
        }
        for (key, values) in [("redact", &self.redact), ("extra", &self.extra)] {
            for value in values {
                pairs.append_pair(key, value);
            }
        }
        drop(pairs);
        url
    }

    pub(crate) fn stream_url(
        &self,
        base: &Url,
        language: Option<&str>,
        pcm: crate::audio::Pcm,
    ) -> Url {
        let mut url = self.url(base, language);
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("encoding", "linear16")
            .append_pair("sample_rate", &pcm.rate.to_string())
            .append_pair("channels", &pcm.channels.to_string());
        for (key, value) in [
            ("numerals", self.numerals),
            ("profanity_filter", self.profanity_filter),
            ("detect_entities", self.detect_entities),
            ("multichannel", self.multichannel),
            ("dictation", self.dictation),
            ("interim_results", self.interim_results),
            ("vad_events", self.vad_events),
        ] {
            pairs.append_pair(key, flag(value));
        }
        if self.diarize_model.is_none() {
            pairs.append_pair("diarize", flag(self.diarize));
        }
        let endpointing = match self.endpointing {
            Endpointing::Enabled(v) => flag(v).to_owned(),
            Endpointing::Milliseconds(v) => v.to_string(),
        };
        pairs.append_pair("endpointing", &endpointing);
        for (key, value) in [
            ("version", self.version.as_deref()),
            ("tag", self.tag.as_deref()),
        ] {
            if let Some(value) = value {
                pairs.append_pair(key, value);
            }
        }
        if let Some(ms) = self.utterance_end_ms {
            pairs.append_pair("utterance_end_ms", &ms.to_string());
        }
        for (key, values) in [
            ("keywords", &self.keywords),
            ("keyterm", &self.keyterm),
            ("search", &self.search),
            ("replace", &self.replace),
        ] {
            for value in values {
                pairs.append_pair(key, value);
            }
        }
        drop(pairs);
        url
    }
}

fn flag(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

// Python accepts None for optional lists and for Flux without a language hint.
fn nullable<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    use serde::Deserialize as _;
    Option::<T>::deserialize(de).map(Option::unwrap_or_default)
}
