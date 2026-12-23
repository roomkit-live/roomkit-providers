//! Recognition settings. Credentials are attached separately after deserialization.
use crate::{Result, RimeInputError};
use roomkit_providers_client::realtime::websocket_url;
use serde::Deserialize;
use std::fmt;

/// One-utterance speech settings.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RimeSTTConfig {
    /// The Rime API credential.
    #[serde(skip)]
    pub api_key: String,
    /// BCP 47 language, or `auto` for detection. Defaults to English.
    pub language: String,
    /// Recognition style: `written` (default), `verbatim` or `tagged`.
    pub mode: String,
    /// Names or phrases to favor, at most 1024 UTF-8 bytes joined by a comma and a space.
    pub context_terms: Vec<String>,
    /// Service endpoint. Unencrypted connections are limited to loopback peers.
    pub websocket_url: String,
    /// Total budget including connection, input and decoding, at most 120 seconds.
    pub timeout_s: f64,
    /// Budget for connection and acknowledgement.
    pub connect_timeout_s: f64,
    /// Maximum time to wait for the final after the end marker.
    pub final_timeout_s: f64,
}

impl fmt::Debug for RimeSTTConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RimeSTTConfig")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}
impl Default for RimeSTTConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            language: "en".into(),
            mode: "written".into(),
            context_terms: vec![],
            websocket_url: "wss://stt.api.rime.ai/ws".into(),
            timeout_s: 120.,
            connect_timeout_s: 10.,
            final_timeout_s: 10.,
        }
    }
}
impl RimeSTTConfig {
    /// Configure an English written transcription with the supplied credential.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            api_key: key.into(),
            ..Self::default()
        }
    }

    pub(super) fn validate(&self) -> Result<()> {
        if self.api_key.is_empty() || !self.api_key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("invalid Rime key".into());
        }
        websocket_url(&self.websocket_url, "Rime")?;
        if self.timeout_s > 120.
            || [self.timeout_s, self.connect_timeout_s, self.final_timeout_s]
                .into_iter()
                .any(|v| !(1e-9..=f64::from(u32::MAX)).contains(&v))
        {
            return Err("invalid Rime timeout".into());
        }
        if self.context_terms.iter().any(|term| term.trim().is_empty())
            || self.context_terms.join(", ").len() > 1024
        {
            return Err("invalid Rime context terms".into());
        }
        self.language_for(None)?;
        Ok(())
    }

    /// The 13 languages available on the direct WebSocket API.
    pub const LANGUAGES: &'static [&'static str] = &[
        "ar", "cmn", "de", "en", "es", "fr", "hi", "id", "it", "ja", "ko", "nl", "pt",
    ];

    pub(super) fn language_for(&self, override_tag: Option<&str>) -> Result<Option<&'static str>> {
        let tag = override_tag.unwrap_or(&self.language).to_ascii_lowercase();
        let mut parts = tag.split('-');
        let primary = parts.next().unwrap_or_default();
        let invalid = RimeInputError("unsupported Rime language or mode");
        for part in parts {
            if part.is_empty()
                || part.len() > 8
                || !part.bytes().all(|c| c.is_ascii_alphanumeric())
                || (primary == "zh"
                    && part.len() == 3
                    && part.bytes().all(|c| c.is_ascii_alphabetic())
                    && part != "cmn")
            {
                return Err(invalid.into());
            }
        }
        // Omit the wire field for automatic detection. Known tags use
        // the catalog's canonical spelling, independent of regional hints.
        let language = match primary {
            "auto" if tag == "auto" => None,
            "und" => None,
            "zh" => Some("cmn"),
            _ => Some(
                Self::LANGUAGES
                    .iter()
                    .copied()
                    .find(|code| *code == primary)
                    .ok_or(invalid)?,
            ),
        };
        match self.mode.as_str() {
            "written" => Ok(language),
            "verbatim" if language != Some("id") => Ok(language),
            "tagged"
                if matches!(
                    language,
                    None | Some("de" | "en" | "es" | "fr" | "it" | "nl")
                ) =>
            {
                Ok(language)
            }
            _ => Err(invalid.into()),
        }
    }
}
