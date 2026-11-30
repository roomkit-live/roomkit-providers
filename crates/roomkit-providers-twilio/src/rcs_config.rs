//! What the RCS provider is configured with: Python's `TwilioRCSConfig`,
//! and the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::{
    API_BASE_URL, MASK, api_base_url, base_url, five_seconds, seconds, ten_seconds,
};

/// Twilio's account, its auth token, its RCS-enabled messaging service and
/// the endpoint: Python's `TwilioRCSConfig`, built with
/// [`TwilioRcsConfig::new`] and struct update.
///
/// Its `Debug` never prints the auth token, and its JSON form masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct TwilioRcsConfig {
    /// The account's sid: the user of the Basic credentials each request
    /// carries, and a segment of the Messages endpoint's path, written as
    /// it is.
    pub account_sid: String,
    /// The account's auth token: the password of the Basic credentials, and
    /// the key a webhook's signature is checked with.
    pub auth_token: String,
    /// The RCS-enabled messaging service every message is sent through: the
    /// provider's sender.
    pub messaging_service_sid: String,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// Twilio's REST host unless given. Another one (a sandbox, a local
    /// fake under test) must be HTTPS, or HTTP on this machine only: the
    /// credentials ride every request. The provider refuses any other.
    pub api_base_url: String,
}

impl TwilioRcsConfig {
    /// The configuration of the account `account_sid`, whose auth token is
    /// `auth_token`, sending through `messaging_service_sid`, with Python's
    /// defaults.
    pub fn new(
        account_sid: impl Into<String>,
        auth_token: impl Into<String>,
        messaging_service_sid: impl Into<String>,
    ) -> Self {
        Self {
            account_sid: account_sid.into(),
            auth_token: auth_token.into(),
            messaging_service_sid: messaging_service_sid.into(),
            timeout: ten_seconds(),
            connect_timeout: five_seconds(),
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

impl fmt::Debug for TwilioRcsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let auth_token = if self.auth_token.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("TwilioRcsConfig")
            .field("account_sid", &self.account_sid)
            .field("auth_token", &auth_token)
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
#[serde(expecting = "a Twilio RCS configuration, as a JSON object")]
struct Form {
    account_sid: String,
    auth_token: String,
    messaging_service_sid: String,
    #[serde(default = "ten_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default = "api_base_url", deserialize_with = "base_url")]
    api_base_url: String,
}

impl<'de> Deserialize<'de> for TwilioRcsConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            account_sid: form.account_sid,
            auth_token: form.auth_token,
            messaging_service_sid: form.messaging_service_sid,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            api_base_url: form.api_base_url,
        })
    }
}

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the auth token masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    account_sid: &'a str,
    auth_token: &'a str,
    messaging_service_sid: &'a str,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: &'a str,
}

impl Serialize for TwilioRcsConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            account_sid: &self.account_sid,
            auth_token: MASK,
            messaging_service_sid: &self.messaging_service_sid,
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

    /// Python's `TwilioRCSConfig(...).model_dump(mode="json")`, the token
    /// masked, and read back with Python's defaults; a configuration
    /// without its messaging service is refused, as Python's model refuses
    /// it.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_token() {
        let config = TwilioRcsConfig::new("AC1", "placeholder-not-a-key", "MG1");
        let written = serde_json::to_value(&config).unwrap();
        let dumped = json!({
            "account_sid": "AC1",
            "auth_token": "**********",
            "messaging_service_sid": "MG1",
            "timeout": 10.0,
            "connect_timeout": 5.0,
            "api_base_url": "https://api.twilio.com",
        });
        assert_eq!(written.to_string(), dumped.to_string());
        assert!(!format!("{config:?}").contains("placeholder-not-a-key"));
        let read: TwilioRcsConfig = serde_json::from_value(json!({
            "account_sid": "AC1",
            "auth_token": "placeholder-not-a-key",
            "messaging_service_sid": "MG1",
            "api_base_url": "https://twilio.example.com/base/",
        }))
        .unwrap();
        assert_eq!(
            read.api_url(),
            "https://twilio.example.com/base/2010-04-01/Accounts/AC1/Messages.json"
        );
        let unserviced = json!({"account_sid": "AC1", "auth_token": "placeholder-not-a-key"});
        assert!(serde_json::from_value::<TwilioRcsConfig>(unserviced).is_err());
    }
}
