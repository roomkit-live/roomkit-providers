//! Validate client settings before opening the transcription WebSocket.
use crate::{AzureMAIInputError, Result};
use roomkit_providers_client::realtime::websocket_url;
use serde::Deserialize;
use std::fmt;
use url::Url;

const PATH: &str = "/mai/v1/realtime";

/// Credentials and deployment for a Foundry speech resource.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AzureMAISTTConfig {
    /// Foundry resource URL or its MAI realtime endpoint.
    pub endpoint: String,
    /// Resource key, sent as the api-key header.
    #[serde(skip)]
    pub api_key: String,
    /// Name of the deployment on this resource.
    pub deployment: String,
    /// Optional language hint. Automatic detection is the default.
    pub language: Option<String>,
    /// Time budget for each connection and setup step, in seconds.
    pub handshake_timeout_s: f64,
    /// Time allowed after committing the last sample, in seconds.
    pub final_timeout_s: f64,
}

impl fmt::Debug for AzureMAISTTConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AzureMAISTTConfig").finish_non_exhaustive()
    }
}

impl Default for AzureMAISTTConfig {
    fn default() -> Self {
        Self::new("", "")
    }
}

impl AzureMAISTTConfig {
    /// Configure a resource using the default MAI streaming deployment.
    pub fn new(endpoint: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            api_key: api_key.into(),
            deployment: "MAI-Transcribe-2-Streaming".into(),
            language: None,
            handshake_timeout_s: 10.0,
            final_timeout_s: 10.0,
        }
    }

    /// Explicit hints supported by the SDK. Some catalog languages
    /// (as, or and pa) were refused by the streaming endpoint.
    pub const LANGUAGES: &'static [&'static str] = &[
        "af", "ar", "az", "bg", "bn", "bs", "ca", "cs", "da", "de", "el", "en", "es", "et", "fa",
        "fi", "fil", "fr", "gl", "gu", "he", "hi", "hu", "hy", "id", "is", "it", "ja", "kk", "kn",
        "ko", "lt", "lv", "mk", "ml", "mr", "ms", "nb", "ne", "nl", "pl", "pt", "ro", "ru", "sk",
        "sl", "sv", "sw", "ta", "te", "th", "tr", "uk", "ur", "vi", "yue", "zh",
    ];

    pub(super) fn language_for(&self, hint: Option<&str>) -> Result<Option<&'static str>> {
        let Some(tag) = hint.or(self.language.as_deref()) else {
            return Ok(None);
        };
        let code = tag.trim().split(['-', '_']).next().unwrap_or_default();
        let supported = Self::LANGUAGES
            .iter()
            .copied()
            .find(|x| x.eq_ignore_ascii_case(code))
            .ok_or(AzureMAIInputError(
                "MAI-Transcribe does not support this language",
            ))?;
        Ok(Some(supported))
    }

    pub(super) fn socket_url(&self) -> Result<Url> {
        if self.api_key.is_empty() || !self.api_key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("invalid Azure API key".into());
        }
        if self.deployment.trim().is_empty() {
            return Err("missing Azure deployment".into());
        }
        for budget in [self.handshake_timeout_s, self.final_timeout_s] {
            if !(1e-9..=f64::from(u32::MAX)).contains(&budget) {
                return Err("invalid Azure STT timeout".into());
            }
        }
        self.language_for(None)?;
        let mut url =
            Url::parse(self.endpoint.trim()).map_err(|_| "invalid Foundry resource URL")?;
        match url.scheme() {
            "https" | "wss" => url.set_scheme("wss"),
            "http" | "ws" => url.set_scheme("ws"),
            _ => Err(()),
        }
        .map_err(|()| "invalid Foundry resource URL")?;
        if !matches!(url.path().trim_end_matches('/'), "" | PATH) {
            return Err("expected the resource root or MAI realtime path".into());
        }
        url.set_path(PATH);
        url.set_query(Some("intent=transcription"));
        url.set_fragment(None);
        websocket_url(url.as_str(), "AzureMAISTT")
    }
}
