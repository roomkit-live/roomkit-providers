//! Meta Muse providers for conversation, images, speech recognition and realtime voice.
//! Voice Transcribe and Realtime Voice use separate WebSocket protocols.
pub mod realtime;
pub use realtime::{
    MetaDelegation, MetaHistoryRole, MetaHistoryTurn, MetaRealtimeConfig, MetaRealtimeProvider,
};
pub use roomkit_providers_openai::{
    Meta, MetaConfig, MetaImage, MetaImageConfig, MuseInference, MuseInferenceConfig,
};

mod media;
mod responses;
mod video;
pub use media::MetaMedia;
pub use responses::MediaInput;
pub use roomkit_providers_client::video::{VideoGenerationProvider, VideoJob, VideoStatus};
pub use video::{MetaVideoJob, MetaVideoRequest, VideoReference};

mod audio;
mod batch;
mod error;
pub use error::MetaSttError;
mod protocol;
mod stream;
use futures_util::TryStreamExt as _;
use roomkit::{
    ChannelError,
    voice::{SttAudio, SttProvider, TranscriptionResult, VoiceFuture},
};
use serde_json::{Value, json};
use std::time::Duration;

/// Names accepted by the speech recognizer for language bias.
pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "Arabic",
    "Bengali",
    "Dutch",
    "English",
    "French",
    "German",
    "Hebrew",
    "Hindi",
    "Indonesian",
    "Italian",
    "Japanese",
    "Kannada",
    "Korean",
    "Malay",
    "Mandarin Chinese",
    "Marathi",
    "Polish",
    "Portuguese",
    "Spanish",
    "Tagalog",
    "Tamil",
    "Telugu",
    "Thai",
    "Turkish",
    "Vietnamese",
];

fn loopback(url: &url::Url) -> bool {
    url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    })
}
/// How Meta delimits turns and whether finals carry speaker labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MetaSttMode {
    #[default]
    /// Let the service detect the end of each utterance.
    Endpointing,
    /// Yield one final after closing the audio input.
    PushToTalk,
    /// Follow speakers across utterances on one continuous connection.
    Diarization,
}
impl MetaSttMode {
    fn wire(self) -> &'static str {
        match self {
            Self::Endpointing => "ENDPOINTING",
            Self::PushToTalk => "PUSH_TO_TALK",
            Self::Diarization => "DIARIZATION",
        }
    }
}
/// Language hints use Meta's names (for instance `French`).
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaSttConfig {
    /// API credential sent only to the configured endpoints.
    #[serde(skip)]
    pub api_key: String,
    /// Meta Voice Transcribe model ID.
    pub model: String,
    /// Streaming recognition mode.
    pub mode: MetaSttMode,
    /// Vocabulary hints for recognition.
    pub keywords: Vec<String>,
    /// Language names that the recognizer should favor.
    pub language_bias: Vec<String>,
    /// Base URL for file transcription.
    pub base_url: String,
    /// WebSocket endpoint for streaming.
    pub realtime_url: String,
    /// File request and streaming drain timeout in seconds.
    pub timeout_s: u32,
    /// Maximum time to connect and receive the handshake acknowledgement.
    pub handshake_timeout_s: u32,
}
impl std::fmt::Debug for MetaSttConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetaSttConfig")
            .field("model", &self.model)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}
impl MetaSttConfig {
    /// Use the hosted Muse model with server endpointing.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: "muse-voice-transcribe-1.0".into(),
            mode: MetaSttMode::default(),
            keywords: Vec::new(),
            language_bias: Vec::new(),
            base_url: "https://api.meta.ai/v1".into(),
            realtime_url: "wss://api.meta.ai/v1/asr/realtime".into(),
            timeout_s: 60,
            handshake_timeout_s: 10,
        }
    }
    fn fields(&self, mode: MetaSttMode) -> serde_json::Map<String, Value> {
        let mut fields = serde_json::Map::new();
        fields.insert("mode".into(), mode.wire().into());
        fields.insert("model".into(), self.model.clone().into());
        if !self.keywords.is_empty() {
            fields.insert("keywords".into(), json!(self.keywords));
        }
        if !self.language_bias.is_empty() {
            fields.insert("languageBias".into(), json!(self.language_bias));
        }
        fields
    }
}
/// Live and recorded speech recognizer. Credentials are excluded from debug output.
#[derive(Debug)]
pub struct MetaSttProvider {
    config: MetaSttConfig,
    http: tokio::sync::OnceCell<reqwest::Client>,
}
impl MetaSttProvider {
    /// # Errors
    /// Rejects invalid credentials, endpoints and language hints before opening a stream.
    pub fn new(config: MetaSttConfig) -> Result<Self, ChannelError> {
        if config.api_key.trim().is_empty() || !config.api_key.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("invalid Meta API key".into());
        }
        roomkit_providers_client::realtime::websocket_url(&config.realtime_url, "Meta")?;
        let url = url::Url::parse(&config.base_url)?;
        if !(url.scheme() == "https" || url.scheme() == "http" && loopback(&url))
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("Meta REST requires HTTPS or a loopback endpoint".into());
        }
        if config
            .language_bias
            .iter()
            .any(|l| !SUPPORTED_LANGUAGES.contains(&l.as_str()))
        {
            return Err(
                "Meta language_bias requires a supported language name such as French".into(),
            );
        }
        Ok(Self {
            config,
            http: tokio::sync::OnceCell::new(),
        })
    }
}
impl SttProvider for MetaSttProvider {
    fn name(&self) -> &'static str {
        "MetaSTT"
    }
    fn supports_diarization(&self) -> bool {
        self.config.mode == MetaSttMode::Diarization
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_speech_end(&self) -> bool {
        true
    }
    fn keeps_stream_across_turns(&self) -> bool {
        self.config.mode != MetaSttMode::PushToTalk
    }
    fn transcribe<'a>(
        &'a self,
        audio: SttAudio,
        _language: Option<&'a str>,
    ) -> VoiceFuture<'a, TranscriptionResult> {
        Box::pin(async move {
            self.batch(audio)
                .await
                .map_err(|e| MetaSttError::without_key(e, &self.config.api_key))
        })
    }
    fn transcribe_stream<'a>(
        &'a self,
        audio: stream::Audio<'a>,
        _language: Option<&'a str>,
    ) -> stream::Results<'a> {
        Box::pin(
            stream::recognize(self, audio)
                .map_err(|e| MetaSttError::without_key(e, &self.config.api_key)),
        )
    }
}
