//! What the provider is configured with: Python's `SendGridConfig`, and
//! the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// SendGrid's Mail Send endpoint.
const MAIL_SEND: &str = "https://api.sendgrid.com/v3/mail/send";

/// SendGrid's key, the sender and the endpoint: Python's `SendGridConfig`,
/// built with [`SendGridConfig::new`] and struct update.
///
/// Its `Debug` never prints the API key.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGridConfig {
    /// The key, sent as a bearer token.
    pub api_key: String,
    /// The sender of a message whose channel names none.
    pub from_email: String,
    /// The sender's name, when it is no empty text.
    pub from_name: Option<String>,
    /// The Mail Send endpoint: SendGrid's unless given. Another one (a
    /// local fake under test) must be HTTPS, or HTTP on this machine only:
    /// the key rides every request. The provider refuses any other.
    pub base_url: String,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
}

impl SendGridConfig {
    /// The configuration sending as `from_email` with `api_key`, with
    /// Python's defaults.
    pub fn new(api_key: impl Into<String>, from_email: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            from_email: from_email.into(),
            from_name: None,
            base_url: MAIL_SEND.to_owned(),
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
        }
    }
}

impl fmt::Debug for SendGridConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let api_key = if self.api_key.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("SendGridConfig")
            .field("api_key", &api_key)
            .field("from_email", &self.from_email)
            .field("from_name", &self.from_name)
            .field("base_url", &self.base_url)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

/// The configuration as it is read: Python's members, its defaults, its
/// base URL checked as its validator checks it and kept without its
/// trailing slashes. A member Python does not have is ignored, as Python
/// ignores it.
#[derive(Deserialize)]
#[serde(expecting = "a SendGrid configuration, as a JSON object")]
struct Form {
    api_key: String,
    from_email: String,
    #[serde(default)]
    from_name: Option<String>,
    #[serde(default = "mail_send", deserialize_with = "base_url")]
    base_url: String,
    #[serde(default = "thirty_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
}

impl<'de> Deserialize<'de> for SendGridConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            api_key: form.api_key,
            from_email: form.from_email,
            from_name: form.from_name,
            base_url: form.base_url,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
        })
    }
}

fn mail_send() -> String {
    MAIL_SEND.to_owned()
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

/// How a key is written in a configuration's JSON form.
const MASK: &str = "**********";

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the key masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    api_key: &'a str,
    from_email: &'a str,
    from_name: Option<&'a str>,
    base_url: &'a str,
    timeout: f64,
    connect_timeout: f64,
}

impl Serialize for SendGridConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            api_key: MASK,
            from_email: &self.from_email,
            from_name: self.from_name.as_deref(),
            base_url: &self.base_url,
            timeout: self.timeout.as_secs_f64(),
            connect_timeout: self.connect_timeout.as_secs_f64(),
        }
        .serialize(serializer)
    }
}
