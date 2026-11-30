//! What the RCS provider is configured with: Python's `TelnyxRCSConfig`,
//! and the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::{
    API_BASE_URL, MASK, api_base_url, base_url, five_seconds, seconds, ten_seconds,
};

/// Telnyx's API key, the RCS agent, the messaging profile and the endpoint:
/// Python's `TelnyxRCSConfig`, built with [`TelnyxRcsConfig::new`] and
/// struct update.
///
/// Its `Debug` never prints the API key, and its JSON form masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct TelnyxRcsConfig {
    /// The API key each request carries as a bearer.
    pub api_key: String,
    /// The RCS agent every message is sent as: the provider's sender, and
    /// a segment of the path a number's capability is asked at.
    pub agent_id: String,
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

impl TelnyxRcsConfig {
    /// The configuration whose API key is `api_key`, sending as the agent
    /// `agent_id`, with Python's defaults.
    pub fn new(api_key: impl Into<String>, agent_id: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            agent_id: agent_id.into(),
            messaging_profile_id: None,
            timeout: ten_seconds(),
            connect_timeout: five_seconds(),
            api_base_url: API_BASE_URL.to_owned(),
        }
    }
}

impl fmt::Debug for TelnyxRcsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let api_key = if self.api_key.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("TelnyxRcsConfig")
            .field("api_key", &api_key)
            .field("agent_id", &self.agent_id)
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
#[serde(expecting = "a Telnyx RCS configuration, as a JSON object")]
struct Form {
    api_key: String,
    agent_id: String,
    #[serde(default)]
    messaging_profile_id: Option<String>,
    #[serde(default = "ten_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default = "api_base_url", deserialize_with = "base_url")]
    api_base_url: String,
}

impl<'de> Deserialize<'de> for TelnyxRcsConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            api_key: form.api_key,
            agent_id: form.agent_id,
            messaging_profile_id: form.messaging_profile_id,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            api_base_url: form.api_base_url,
        })
    }
}

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the API key masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    api_key: &'a str,
    agent_id: &'a str,
    messaging_profile_id: Option<&'a str>,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: &'a str,
}

impl Serialize for TelnyxRcsConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            api_key: MASK,
            agent_id: &self.agent_id,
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

    /// Python's `TelnyxRCSConfig(...).model_dump(mode="json")`, the key
    /// masked, and read back with Python's defaults; a configuration
    /// without its agent is refused, as Python's model refuses it.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_key() {
        let config = TelnyxRcsConfig::new("placeholder-not-a-key", "agent");
        let written = serde_json::to_value(&config).unwrap();
        let dumped = json!({
            "api_key": "**********",
            "agent_id": "agent",
            "messaging_profile_id": null,
            "timeout": 10.0,
            "connect_timeout": 5.0,
            "api_base_url": "https://api.telnyx.com",
        });
        assert_eq!(written.to_string(), dumped.to_string());
        assert!(!format!("{config:?}").contains("placeholder-not-a-key"));
        let read: TelnyxRcsConfig = serde_json::from_value(json!({
            "api_key": "placeholder-not-a-key",
            "agent_id": "agent",
            "api_base_url": "https://telnyx.example.com/base/",
        }))
        .unwrap();
        assert_eq!(read.api_base_url, "https://telnyx.example.com/base");
        let agentless = json!({"api_key": "placeholder-not-a-key"});
        assert!(serde_json::from_value::<TelnyxRcsConfig>(agentless).is_err());
    }
}
