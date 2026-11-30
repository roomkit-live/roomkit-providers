//! What the provider is configured with: Python's `VoiceMeUpConfig`, and
//! the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// VoiceMeUp's production host.
const PRODUCTION: &str = "https://clients.voicemeup.com";

/// VoiceMeUp's sandbox host.
const SANDBOX: &str = "https://dev-clients.voicemeup.com";

/// VoiceMeUp's user, its auth token, the sender and the endpoint:
/// Python's `VoiceMeUpConfig`, built with [`VoiceMeUpConfig::new`] and
/// struct update.
///
/// Its `Debug` never prints the auth token, and its JSON form masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct VoiceMeUpConfig {
    /// The user, which each request's form names.
    pub username: String,
    /// The auth token, which each request's form carries, where a proxy or
    /// a server's log may keep it, as VoiceMeUp's API takes it.
    pub auth_token: String,
    /// The number a message is sent from when its send names none.
    pub from_number: String,
    /// `sandbox` for VoiceMeUp's sandbox host; any other, `production` by
    /// default, for its production host.
    pub environment: String,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// The API host, the environment's unless given. Another one (a local
    /// fake under test) must be HTTPS, or HTTP on this machine only: the
    /// token rides every request. A configuration read from its JSON form
    /// refuses any other; [`VoiceMeUpSms::new`](crate::VoiceMeUpSms::new)
    /// refuses it too.
    pub api_base_url: Option<String>,
}

impl VoiceMeUpConfig {
    /// The configuration of the user `username`, whose auth token is
    /// `auth_token`, sending from `from_number`, with Python's defaults.
    pub fn new(
        username: impl Into<String>,
        auth_token: impl Into<String>,
        from_number: impl Into<String>,
    ) -> Self {
        Self {
            username: username.into(),
            auth_token: auth_token.into(),
            from_number: from_number.into(),
            environment: "production".to_owned(),
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
            api_base_url: None,
        }
    }

    /// The API's base, Python's `base_url`: the host (`api_base_url`
    /// without its trailing slashes, else the sandbox's for the environment
    /// `sandbox`, else production's), then `/api/v1.1/json/`.
    #[must_use]
    pub fn base_url(&self) -> String {
        let host = match self.api_base_url.as_deref() {
            Some(base) if !base.is_empty() => base.trim_end_matches('/'),
            _ if self.environment == "sandbox" => SANDBOX,
            _ => PRODUCTION,
        };
        format!("{host}/api/v1.1/json/")
    }
}

impl fmt::Debug for VoiceMeUpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let auth_token = if self.auth_token.is_empty() {
            "none"
        } else {
            "hidden"
        };
        f.debug_struct("VoiceMeUpConfig")
            .field("username", &self.username)
            .field("auth_token", &auth_token)
            .field("from_number", &self.from_number)
            .field("environment", &self.environment)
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
#[serde(expecting = "a VoiceMeUp configuration, as a JSON object")]
struct Form {
    username: String,
    auth_token: String,
    from_number: String,
    #[serde(default = "production")]
    environment: String,
    #[serde(default = "ten_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default, deserialize_with = "base_url")]
    api_base_url: Option<String>,
}

impl<'de> Deserialize<'de> for VoiceMeUpConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            username: form.username,
            auth_token: form.auth_token,
            from_number: form.from_number,
            environment: form.environment,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            api_base_url: form.api_base_url,
        })
    }
}

fn production() -> String {
    "production".to_owned()
}

fn ten_seconds() -> Duration {
    Duration::from_secs(10)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

/// Reads a base URL as Python's validator takes it, `None` as it is:
/// refused in its words.
fn base_url<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let Some(written) = Option::<String>::deserialize(deserializer)? else {
        return Ok(None);
    };
    roomkit_providers_http::validate_api_base_url(&written)
        .map(|taken| Some(taken.to_owned()))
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
/// the auth token masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    username: &'a str,
    auth_token: &'a str,
    from_number: &'a str,
    environment: &'a str,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: Option<&'a str>,
}

impl Serialize for VoiceMeUpConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            username: &self.username,
            auth_token: MASK,
            from_number: &self.from_number,
            environment: &self.environment,
            timeout: self.timeout.as_secs_f64(),
            connect_timeout: self.connect_timeout.as_secs_f64(),
            api_base_url: self.api_base_url.as_deref(),
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Python's `VoiceMeUpConfig(...).model_dump(mode="json")`, the token
    /// masked, and its hosts.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_token() {
        let config = VoiceMeUpConfig::new("desk", "placeholder-not-a-key", "+15145551234");
        assert_eq!(
            serde_json::to_value(&config).unwrap(),
            json!({
                "username": "desk",
                "auth_token": "**********",
                "from_number": "+15145551234",
                "environment": "production",
                "timeout": 10.0,
                "connect_timeout": 5.0,
                "api_base_url": null,
            })
        );
        assert!(!format!("{config:?}").contains("placeholder-not-a-key"));
        assert_eq!(
            config.base_url(),
            "https://clients.voicemeup.com/api/v1.1/json/"
        );
        let sandbox = VoiceMeUpConfig {
            environment: "sandbox".to_owned(),
            ..config.clone()
        };
        assert_eq!(
            sandbox.base_url(),
            "https://dev-clients.voicemeup.com/api/v1.1/json/"
        );
        let capitals = VoiceMeUpConfig {
            environment: "Sandbox".to_owned(),
            ..config
        };
        assert_eq!(
            capitals.base_url(),
            "https://clients.voicemeup.com/api/v1.1/json/"
        );
    }
}
