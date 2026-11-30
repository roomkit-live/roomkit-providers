//! What the provider is configured with: Python's `TwilioConfig`, and the
//! JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Twilio's REST host.
pub(crate) const API_BASE_URL: &str = "https://api.twilio.com";

/// Twilio's account, its auth token, the sender and the endpoint: Python's
/// `TwilioConfig`, built with [`TwilioConfig::new`] and struct update.
///
/// Its `Debug` never prints the auth token, and its JSON form masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct TwilioConfig {
    /// The account's sid: the user of the Basic credentials each request
    /// carries, and a segment of the Messages endpoint's path, written as
    /// it is.
    pub account_sid: String,
    /// The account's auth token: the password of the Basic credentials, and
    /// the key a webhook's signature is checked with.
    pub auth_token: String,
    /// The number a message is sent from when its send names none.
    pub from_number: String,
    /// The messaging service a message is sent through, in place of a
    /// sender, when it is no empty text.
    pub messaging_service_sid: Option<String>,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// Twilio's REST host unless given. Another one (a sandbox, a local
    /// fake under test) must be HTTPS, or HTTP on this machine only: the
    /// credentials ride every request. The provider refuses any other.
    pub api_base_url: String,
}

impl TwilioConfig {
    /// The configuration of the account `account_sid`, whose auth token is
    /// `auth_token`, sending from `from_number`, with Python's defaults.
    pub fn new(
        account_sid: impl Into<String>,
        auth_token: impl Into<String>,
        from_number: impl Into<String>,
    ) -> Self {
        Self {
            account_sid: account_sid.into(),
            auth_token: auth_token.into(),
            from_number: from_number.into(),
            messaging_service_sid: None,
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
            api_base_url: API_BASE_URL.to_owned(),
        }
    }

    /// The account's Messages endpoint, Python's `api_url`: the base URL
    /// without its trailing slashes, then
    /// `/2010-04-01/Accounts/<account_sid>/Messages.json`.
    #[must_use]
    pub fn api_url(&self) -> String {
        let base = self.api_base_url.trim_end_matches('/');
        format!(
            "{base}/2010-04-01/Accounts/{}/Messages.json",
            self.account_sid
        )
    }
}

impl fmt::Debug for TwilioConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let auth_token = if self.auth_token.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("TwilioConfig")
            .field("account_sid", &self.account_sid)
            .field("auth_token", &auth_token)
            .field("from_number", &self.from_number)
            .field("messaging_service_sid", &self.messaging_service_sid)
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
#[serde(expecting = "a Twilio configuration, as a JSON object")]
struct Form {
    account_sid: String,
    auth_token: String,
    from_number: String,
    #[serde(default)]
    messaging_service_sid: Option<String>,
    #[serde(default = "ten_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default = "api_base_url", deserialize_with = "base_url")]
    api_base_url: String,
}

impl<'de> Deserialize<'de> for TwilioConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            account_sid: form.account_sid,
            auth_token: form.auth_token,
            from_number: form.from_number,
            messaging_service_sid: form.messaging_service_sid,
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
/// the auth token masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    account_sid: &'a str,
    auth_token: &'a str,
    from_number: &'a str,
    messaging_service_sid: Option<&'a str>,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: &'a str,
}

impl Serialize for TwilioConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            account_sid: &self.account_sid,
            auth_token: MASK,
            from_number: &self.from_number,
            messaging_service_sid: self.messaging_service_sid.as_deref(),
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

    /// Python's `TwilioConfig(...).model_dump(mode="json")`, the token
    /// masked, and read back with Python's defaults.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_token() {
        let config = TwilioConfig::new("AC1", "placeholder-not-a-key", "+15145551234");
        let written = serde_json::to_value(&config).unwrap();
        let dumped = json!({
            "account_sid": "AC1",
            "auth_token": "**********",
            "from_number": "+15145551234",
            "messaging_service_sid": null,
            "timeout": 10.0,
            "connect_timeout": 5.0,
            "api_base_url": "https://api.twilio.com",
        });
        assert_eq!(written.to_string(), dumped.to_string());
        assert!(!format!("{config:?}").contains("placeholder-not-a-key"));
        let read: TwilioConfig = serde_json::from_value(json!({
            "account_sid": "AC1",
            "auth_token": "placeholder-not-a-key",
            "from_number": "+15145551234",
            "api_base_url": "https://twilio.example.com/base/",
        }))
        .unwrap();
        assert_eq!(read.api_base_url, "https://twilio.example.com/base");
        assert_eq!(
            read.api_url(),
            "https://twilio.example.com/base/2010-04-01/Accounts/AC1/Messages.json"
        );
        assert_eq!(
            (read.timeout, read.connect_timeout),
            (ten_seconds(), five_seconds())
        );
    }
}
