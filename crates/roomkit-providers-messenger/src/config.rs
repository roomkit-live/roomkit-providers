//! What the provider is configured with: Python's `MessengerConfig`, and
//! the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The Graph API's host.
const API_BASE_URL: &str = "https://graph.facebook.com";

/// The Graph API's version unless given.
const API_VERSION: &str = "v21.0";

/// The page's access token, the app's secret, the Graph API's version and
/// the endpoint: Python's `MessengerConfig`, built with
/// [`MessengerConfig::new`] and struct update.
///
/// Its `Debug` never prints the token or the secret, and its JSON form
/// masks them.
#[derive(Clone, PartialEq, Eq)]
pub struct MessengerConfig {
    /// The page's access token, which each request carries as a bearer.
    pub page_access_token: String,
    /// The app's secret, the key a webhook's signature is checked with;
    /// without one, the check is refused.
    pub app_secret: Option<String>,
    /// The Graph API's version, a segment of the endpoint's path.
    pub api_version: String,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// The Graph API's host unless given. Another one (a local fake under
    /// test) must be HTTPS, or HTTP on this machine only: the token rides
    /// every request. The provider refuses any other.
    pub api_base_url: String,
}

impl MessengerConfig {
    /// The configuration of the page whose access token is
    /// `page_access_token`, with Python's defaults.
    pub fn new(page_access_token: impl Into<String>) -> Self {
        Self {
            page_access_token: page_access_token.into(),
            app_secret: None,
            api_version: API_VERSION.to_owned(),
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            api_base_url: API_BASE_URL.to_owned(),
        }
    }

    /// The Send API's endpoint, Python's `base_url`: the base URL without
    /// its trailing slashes, the version, then `/me/messages`.
    #[must_use]
    pub fn base_url(&self) -> String {
        let base = self.api_base_url.trim_end_matches('/');
        format!("{base}/{}/me/messages", self.api_version)
    }
}

impl fmt::Debug for MessengerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = |secret: &str| if secret.is_empty() { "none" } else { "hidden" };
        f.debug_struct("MessengerConfig")
            .field("page_access_token", &shown(&self.page_access_token))
            .field("app_secret", &self.app_secret.as_deref().map(shown))
            .field("api_version", &self.api_version)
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
#[serde(expecting = "a Messenger configuration, as a JSON object")]
struct Form {
    page_access_token: String,
    #[serde(default)]
    app_secret: Option<String>,
    #[serde(default = "api_version")]
    api_version: String,
    #[serde(default = "thirty_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default = "api_base_url", deserialize_with = "base_url")]
    api_base_url: String,
}

impl<'de> Deserialize<'de> for MessengerConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            page_access_token: form.page_access_token,
            app_secret: form.app_secret,
            api_version: form.api_version,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            api_base_url: form.api_base_url,
        })
    }
}

fn api_base_url() -> String {
    API_BASE_URL.to_owned()
}

fn api_version() -> String {
    API_VERSION.to_owned()
}

fn thirty_seconds() -> Duration {
    Duration::from_secs(30)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

/// Reads a base URL as Python's validator takes it: refused in its words.
fn base_url<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let written = String::deserialize(deserializer)?;
    roomkit_providers_http::validate_api_base_url(&written)
        .map(str::to_owned)
        .map_err(D::Error::custom)
}

/// Reads a duration written in seconds, from zero up.
fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let written = f64::deserialize(deserializer)?;
    Duration::try_from_secs_f64(written).map_err(|_| {
        D::Error::custom(format!(
            "a duration in seconds, from zero up, is expected: got {written}"
        ))
    })
}

/// How a secret is written in a configuration's JSON form: pydantic's
/// `SecretStr` in `model_dump(mode="json")`.
const MASK: &str = "**********";

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the token and the secret masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    page_access_token: &'a str,
    app_secret: Option<&'a str>,
    api_version: &'a str,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: &'a str,
}

impl Serialize for MessengerConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            page_access_token: MASK,
            app_secret: self.app_secret.as_ref().map(|_| MASK),
            api_version: &self.api_version,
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

    /// Python's `MessengerConfig(...).model_dump(mode="json")`, the secrets
    /// masked, and read back with Python's defaults.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_secrets() {
        let config = MessengerConfig {
            app_secret: Some("placeholder-not-a-secret".to_owned()),
            ..MessengerConfig::new("placeholder-not-a-key")
        };
        let written = serde_json::to_value(&config).unwrap();
        let dumped = json!({
            "page_access_token": "**********",
            "app_secret": "**********",
            "api_version": "v21.0",
            "timeout": 30.0,
            "connect_timeout": 5.0,
            "api_base_url": "https://graph.facebook.com",
        });
        assert_eq!(written.to_string(), dumped.to_string());
        let shown = format!("{config:?}");
        assert!(!shown.contains("placeholder-not-a-key") && !shown.contains("not-a-secret"));
        let read: MessengerConfig = serde_json::from_value(json!({
            "page_access_token": "placeholder-not-a-key",
            "api_base_url": "https://graph.example.com/base/",
        }))
        .unwrap();
        assert_eq!(
            read.base_url(),
            "https://graph.example.com/base/v21.0/me/messages"
        );
        assert_eq!(read.app_secret, None);
    }
}
