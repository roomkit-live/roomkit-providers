use crate::{NAME, Result};
use roomkit_providers_client::realtime::websocket_url;
use serde::Deserialize;
use serde_json::{Value, json};

/// Built-in voices. An account can also use a custom voice ID.
pub const GROK_VOICES: [&str; 5] = ["eve", "ara", "rex", "sal", "leo"];

/// Complete requests can return a WAV file. Streaming always uses headerless audio.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GrokTTSConfig {
    /// Bearer credential.
    #[serde(skip)]
    pub api_key: String,
    /// Default voice.
    pub voice_id: String,
    /// Language code.
    pub language: String,
    /// pcm, wav, mp3, mulaw or alaw.
    pub codec: String,
    /// Requested sample rate in Hz.
    pub sample_rate: u32,
    /// Bits per second for MP3.
    pub bit_rate: u32,
    /// HTTP service root including API version.
    pub base_url: String,
    /// Full text streaming endpoint.
    pub ws_url: String,
    /// HTTP read and WebSocket inactivity timeout in seconds.
    pub timeout: f64,
    /// Connection budget in seconds.
    pub connect_timeout: f64,
}
impl std::fmt::Debug for GrokTTSConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrokTTSConfig")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}
impl Default for GrokTTSConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            voice_id: "eve".into(),
            language: "en".into(),
            codec: "pcm".into(),
            sample_rate: 24000,
            bit_rate: 128_000,
            base_url: "https://api.x.ai/v1".into(),
            ws_url: "wss://api.x.ai/v1/tts".into(),
            timeout: 60.,
            connect_timeout: 5.,
        }
    }
}
impl GrokTTSConfig {
    /// Select the default English voice.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            ..Self::default()
        }
    }
    pub(super) fn mime(&self) -> Result<&'static str> {
        match self.codec.as_str() {
            "pcm" => Ok("audio/pcm"),
            "wav" => Ok("audio/wav"),
            "mp3" => Ok("audio/mpeg"),
            "alaw" => Ok("audio/alaw"),
            "mulaw" => Ok("audio/basic"),
            _ => Err("invalid Grok speech codec".into()),
        }
    }
    pub(super) fn stream_codec(&self) -> &'static str {
        match self.codec.as_str() {
            "mp3" => "mp3",
            "mulaw" => "mulaw",
            "alaw" => "alaw",
            _ => "pcm",
        }
    }
    pub(super) fn format(&self) -> &'static str {
        match self.stream_codec() {
            "pcm" => "pcm_s16le",
            other => other,
        }
    }
    pub(super) fn body(&self, text: &str, voice: Option<&str>, codec: &str) -> Value {
        let output = if codec == "mp3" {
            json!({"codec":codec,"sample_rate":self.sample_rate,"bit_rate":self.bit_rate})
        } else {
            json!({"codec":codec,"sample_rate":self.sample_rate})
        };
        json!({"text":text,"voice_id":voice.unwrap_or(&self.voice_id),"language":self.language,"output_format":output})
    }
    pub(super) fn socket_url(&self, voice: Option<&str>) -> Result<String> {
        let mut url = websocket_url(&self.ws_url, NAME)?;
        if url.fragment().is_some() {
            return Err("invalid Grok WebSocket URL".into());
        }
        let codec = self.stream_codec();
        url.query_pairs_mut()
            .append_pair("language", &self.language)
            .append_pair("voice", voice.unwrap_or(&self.voice_id))
            .append_pair("codec", codec)
            .append_pair("sample_rate", &self.sample_rate.to_string());
        if codec == "mp3" {
            url.query_pairs_mut()
                .append_pair("bit_rate", &self.bit_rate.to_string());
        }
        Ok(url.into())
    }
}
