use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use roomkit::ChannelError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Which representation of the speaker ZONOS3 should use.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeakerMode {
    /// Speaker embedding only.
    Embedding,
    /// Encoded reference audio.
    Reference,
}

/// A server root, credentials and per-utterance synthesis options.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ZonosTtsConfig {
    /// Server root without the /v2 suffix. HTTP is limited to loopback.
    pub base_url: String,
    /// Optional ZONOS3 access token.
    pub access_token: Option<String>,
    /// Optional speaker cache scope (X-TTS-Session-ID).
    pub session_id: Option<String>,
    /// Text language, e.g. fr, fr-FR or `fr_fr`.
    pub language: String,
    /// Default speaker ID from the live catalog.
    pub voice: Option<String>,
    /// Use the server's choice unless specified.
    pub speaker_mode: Option<SpeakerMode>,
    /// ZONOS3 Mini speaking rate bucket from 0 through 29.
    pub speaking_rate_bucket: Option<u8>,
    /// Leading silence in codec frames, 0 through 30.
    pub silence_prefill_frames: Option<u8>,
    /// Optional reproducible sampling seed.
    pub seed: Option<u32>,
}

impl Default for ZonosTtsConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:1919".into(),
            language: "en-US".into(),
            access_token: None,
            session_id: None,
            voice: None,
            speaker_mode: None,
            speaking_rate_bucket: None,
            silence_prefill_frames: None,
            seed: None,
        }
    }
}

impl fmt::Debug for ZonosTtsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZonosTtsConfig")
            .field(
                "base_url",
                &roomkit_providers_client::endpoint::shown_url(&self.base_url),
            )
            .field("speaker_mode", &self.speaker_mode)
            .finish_non_exhaustive()
    }
}

impl ZonosTtsConfig {
    pub(super) fn prepare(&mut self) -> Result<HeaderMap, ChannelError> {
        if self.voice.as_ref().is_some_and(|v| v.trim().is_empty()) {
            return Err("empty ZONOS3 speaker ID".into());
        }
        if self.speaking_rate_bucket.is_some_and(|b| b >= 30) {
            return Err("ZONOS3 speaking_rate_bucket must be in 0..=29".into());
        }
        if self.silence_prefill_frames.is_some_and(|n| n > 30) {
            return Err("ZONOS3 silence_prefill_frames must be in 0..=30".into());
        }
        let code = self.language.to_ascii_lowercase().replace('-', "_");
        match code.as_str() {
            "en" => "en_us",
            "fr" => "fr_fr",
            "pt" => "pt_br",
            "zh" | "zh_cn" => "cmn",
            "en_us" | "en_gb" | "fr_fr" | "pt_br" | "cmn" => &code,
            _ if code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase()) => &code,
            _ => return Err("expected a ZONOS3 language code or supported locale".into()),
        }
        .clone_into(&mut self.language);

        let mut headers = HeaderMap::new();
        if let Some(token) = self.access_token.take() {
            headers.insert(AUTHORIZATION, sensitive("Bearer ", &token)?);
        }
        if let Some(session) = self.session_id.take() {
            headers.insert("x-tts-session-id", sensitive("", &session)?);
        }
        Ok(headers)
    }
}

fn sensitive(prefix: &str, value: &str) -> Result<HeaderValue, ChannelError> {
    if value.trim().is_empty() {
        return Err("empty ZONOS3 token or session ID".into());
    }
    let mut header = HeaderValue::from_str(&format!("{prefix}{value}"))?;
    header.set_sensitive(true);
    Ok(header)
}
