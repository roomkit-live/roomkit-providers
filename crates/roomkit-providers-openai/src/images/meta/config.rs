//! What a Meta image provider is configured with: Python's
//! `MetaImageConfig`, and its JSON form.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer};

use crate::config::form::seconds;
use crate::endpoint::shown_url;

/// The configuration of a [`MetaImage`](super::MetaImage): Python's
/// `MetaImageConfig`.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "a Meta image configuration, as a JSON object"
)]
pub struct MetaImageConfig {
    /// The key every request carries as a bearer.
    pub api_key: String,
    /// Meta's endpoint: `https://api.meta.ai/v1` unless given.
    #[serde(default = "meta")]
    pub base_url: String,
    /// The model that draws: `muse-image-1.0` unless given.
    #[serde(default = "muse_image")]
    pub model: String,
    /// The tools the generator may use while it draws (`web_search`,
    /// `image_search`, `shell`): none unless given, where Meta turns all
    /// three on for a request that says nothing.
    #[serde(default, deserialize_with = "tools")]
    pub tools: Vec<String>,
    /// How many refinement passes every request asks (`low`, `high`).
    #[serde(default, deserialize_with = "reasoning_strength")]
    pub reasoning_strength: Option<String>,
    /// The moderation every request asks (`auto`, `low`).
    #[serde(default, deserialize_with = "moderation")]
    pub moderation: Option<String>,
    /// The encoding every request asks (`png`, `jpeg`, `webp`).
    #[serde(default, deserialize_with = "output_format")]
    pub output_format: Option<String>,
    /// Stable, pseudonymous identifier of the end user, up to 64 characters.
    #[serde(default)]
    pub safety_identifier: Option<String>,
    /// How long an answer may take: two minutes unless given.
    #[serde(default = "two_minutes", deserialize_with = "seconds")]
    pub timeout: Duration,
    /// How long a connection may take: five seconds unless given.
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    pub connect_timeout: Duration,
}

/// The tools Meta's generator may use.
const TOOLS: &[&str] = &["web_search", "image_search", "shell"];

/// `written`, one of `allowed`, as Python's `Literal` takes it.
fn one_of<E: serde::de::Error>(written: String, allowed: &[&str]) -> Result<String, E> {
    if allowed.contains(&written.as_str()) {
        return Ok(written);
    }
    let allowed = allowed.join(", ");
    Err(E::custom(format!(
        "one of {allowed} is expected: got {written:?}"
    )))
}

fn tools<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let written = Vec::<String>::deserialize(deserializer)?;
    written
        .into_iter()
        .map(|tool| one_of(tool, TOOLS))
        .collect()
}

/// An optional member, one of `allowed` where given.
fn optional_of<'de, D: Deserializer<'de>>(
    deserializer: D,
    allowed: &[&str],
) -> Result<Option<String>, D::Error> {
    let written = Option::<String>::deserialize(deserializer)?;
    written.map(|written| one_of(written, allowed)).transpose()
}

fn reasoning_strength<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    optional_of(d, &["low", "high"])
}

fn moderation<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    optional_of(d, &["auto", "low"])
}

fn output_format<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    optional_of(d, &["png", "jpeg", "webp"])
}

fn meta() -> String {
    "https://api.meta.ai/v1".to_owned()
}

fn muse_image() -> String {
    "muse-image-1.0".to_owned()
}

fn two_minutes() -> Duration {
    Duration::from_secs(120)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

impl MetaImageConfig {
    /// The configuration called with `api_key`, every other member its
    /// default.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: meta(),
            model: muse_image(),
            tools: Vec::new(),
            reasoning_strength: None,
            moderation: None,
            output_format: None,
            safety_identifier: None,
            timeout: two_minutes(),
            connect_timeout: five_seconds(),
        }
    }
}

impl fmt::Debug for MetaImageConfig {
    /// The configuration, its key never shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetaImageConfig")
            .field("base_url", &shown_url(&self.base_url))
            .field("model", &self.model)
            .field("tools", &self.tools)
            .field("reasoning_strength", &self.reasoning_strength)
            .field("moderation", &self.moderation)
            .field("output_format", &self.output_format)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .finish_non_exhaustive()
    }
}
