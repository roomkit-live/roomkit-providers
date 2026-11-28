//! What an xAI image provider is configured with: Python's
//! `XAIImageConfig`, and its JSON form.

use std::fmt;
use std::time::Duration;

use serde::Deserialize;

use crate::config::form::seconds;
use crate::endpoint::shown_url;

/// The configuration of an [`XaiImage`](super::XaiImage): Python's
/// `XAIImageConfig`.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "an xAI image configuration, as a JSON object"
)]
pub struct XaiImageConfig {
    /// The key every request carries as a bearer.
    pub api_key: String,
    /// xAI's endpoint: `https://api.x.ai/v1` unless given.
    #[serde(default = "xai")]
    pub base_url: String,
    /// The model that draws: `grok-imagine-image-2.0` unless given.
    #[serde(default = "grok_imagine")]
    pub model: String,
    /// The rendering effort every request asks.
    #[serde(default)]
    pub quality: Option<String>,
    /// The resolution tier a request asks when it names no size (`1k`,
    /// `2k`).
    #[serde(default)]
    pub resolution: Option<String>,
    /// How long an answer may take: two minutes unless given.
    #[serde(default = "two_minutes", deserialize_with = "seconds")]
    pub timeout: Duration,
    /// How long a connection may take: five seconds unless given.
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    pub connect_timeout: Duration,
}

fn xai() -> String {
    "https://api.x.ai/v1".to_owned()
}

fn grok_imagine() -> String {
    "grok-imagine-image-2.0".to_owned()
}

fn two_minutes() -> Duration {
    Duration::from_secs(120)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

impl XaiImageConfig {
    /// The configuration called with `api_key`, every other member its
    /// default.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: xai(),
            model: grok_imagine(),
            quality: None,
            resolution: None,
            timeout: two_minutes(),
            connect_timeout: five_seconds(),
        }
    }
}

impl fmt::Debug for XaiImageConfig {
    /// The configuration, its key never shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XaiImageConfig")
            .field("base_url", &shown_url(&self.base_url))
            .field("model", &self.model)
            .field("quality", &self.quality)
            .field("resolution", &self.resolution)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .finish_non_exhaustive()
    }
}
