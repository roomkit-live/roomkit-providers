//! What the provider is configured with: Python's `TelnyxConfig`, and the
//! JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Telnyx's API host.
pub(crate) const API_BASE_URL: &str = "https://api.telnyx.com";

/// Telnyx's API key, the sender, the messaging profile and the endpoint:
/// Python's `TelnyxConfig`, built with [`TelnyxConfig::new`] and struct
/// update.
///
/// Its `Debug` never prints the API key, and its JSON form masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct TelnyxConfig {
    /// The API key each request carries as a bearer.
    pub api_key: String,
    /// The number a message is sent from when its send names none.
    pub from_number: String,
    /// The messaging profile a message is sent through, when it is no empty
    /// text.
    pub messaging_profile_id: Option<String>,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// Telnyx's API host unless given. Another one (a local fake under
    /// test) must be HTTPS, or HTTP on this machine only: the key rides
    /// every request. The provider refuses any other.
    pub api_base_url: String,
}

impl TelnyxConfig {
    /// The configuration whose API key is `api_key`, sending from
    /// `from_number`, with Python's defaults.
    pub fn new(api_key: impl Into<String>, from_number: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            from_number: from_number.into(),
            messaging_profile_id: None,
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
            api_base_url: API_BASE_URL.to_owned(),
        }
    }

    /// The Messages endpoint, as Python's provider writes it: the base URL
    /// without its trailing slashes, then `/v2/messages`.
    #[must_use]
    pub fn api_url(&self) -> String {
        format!("{}/v2/messages", self.api_base_url.trim_end_matches('/'))
    }
}

impl fmt::Debug for TelnyxConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let api_key = if self.api_key.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("TelnyxConfig")
            .field("api_key", &api_key)
            .field("from_number", &self.from_number)
            .field("messaging_profile_id", &self.messaging_profile_id)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("api_base_url", &self.api_base_url)
            .finish()
    }
}

/// The configuration as it is read: Python's members, its defaults, its
/// base URL checked as its validator checks it and kept without its
/// trailing slashes. A member Python does not have is ignored, as Python
/// ignores it.
#[derive(Deserialize)]
#[serde(expecting = "a Telnyx configuration, as a JSON object")]
struct Form {
    api_key: String,
    from_number: String,
    #[serde(default)]
    messaging_profile_id: Option<String>,
    #[serde(default = "ten_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default = "api_base_url", deserialize_with = "base_url")]
    api_base_url: String,
}

impl<'de> Deserialize<'de> for TelnyxConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            api_key: form.api_key,
            from_number: form.from_number,
            messaging_profile_id: form.messaging_profile_id,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            api_base_url: form.api_base_url,
        })
    }
}

pub(crate) fn api_base_url() -> String {
    API_BASE_URL.to_owned()
}

pub(crate) fn ten_seconds() -> Duration {
    Duration::from_secs(10)
}

pub(crate) fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

/// Reads a base URL as Python's validator takes it: refused in its words.
pub(crate) fn base_url<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let written = String::deserialize(deserializer)?;
    roomkit_providers_http::validate_api_base_url(&written)
        .map(str::to_owned)
        .map_err(D::Error::custom)
}

/// Reads a duration written in seconds, from zero up.
pub(crate) fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let written = f64::deserialize(deserializer)?;
    Duration::try_from_secs_f64(written).map_err(|_| {
        D::Error::custom(format!(
            "a duration in seconds, from zero up, is expected: got {written}"
        ))
    })
}

/// How a secret is written in a configuration's JSON form: pydantic's
/// `SecretStr` in `model_dump(mode="json")`.
pub(crate) const MASK: &str = "**********";

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the API key masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    api_key: &'a str,
    from_number: &'a str,
    messaging_profile_id: Option<&'a str>,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: &'a str,
}

impl Serialize for TelnyxConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            api_key: MASK,
            from_number: &self.from_number,
            messaging_profile_id: self.messaging_profile_id.as_deref(),
            timeout: self.timeout.as_secs_f64(),
            connect_timeout: self.connect_timeout.as_secs_f64(),
            api_base_url: &self.api_base_url,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Python's `TelnyxConfig(...).model_dump(mode="json")`, the key
    /// masked, and read back with Python's defaults.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_key() {
        let config = TelnyxConfig::new("placeholder-not-a-key", "+15145551234");
        let written = serde_json::to_value(&config).unwrap();
        assert_eq!(
            written,
            json!({
                "api_key": "**********",
                "from_number": "+15145551234",
                "messaging_profile_id": null,
                "timeout": 10.0,
                "connect_timeout": 5.0,
                "api_base_url": "https://api.telnyx.com",
            })
        );
        assert!(!format!("{config:?}").contains("placeholder-not-a-key"));
        let read: TelnyxConfig = serde_json::from_value(json!({
            "api_key": "placeholder-not-a-key",
            "from_number": "+15145551234",
            "api_base_url": "https://telnyx.example/",
        }))
        .unwrap();
        assert_eq!(read.api_url(), "https://telnyx.example/v2/messages");
    }
}
