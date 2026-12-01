//! What the provider is configured with: Python's `HTTPProviderConfig`,
//! and the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use roomkit_providers_http::ValidatePublicUrlOptions;
use serde::de::Error as _;
use serde::ser::SerializeMap as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// The webhook's URL, the secret its bodies are signed with, the waits and
/// the headers: Python's `HTTPProviderConfig`, built with
/// [`HttpProviderConfig::new`] and struct update.
///
/// Its `Debug` never prints the secret, a header's value or the URL's user
/// information, and its JSON form masks the secret (the headers it writes
/// as they are, as Python's dump does).
#[derive(Clone, PartialEq, Eq)]
pub struct HttpProviderConfig {
    /// The URL every message is posted to. It must name a public
    /// destination: a name that resolves to this machine or to a private,
    /// reserved or multicast address is refused, as Python's validator
    /// refuses it.
    pub webhook_url: String,
    /// The key of the HMAC-SHA256 each body is signed with, in the
    /// `X-RoomKit-Signature` header; none signs nothing. An empty one
    /// signs, with an empty key, as Python's.
    pub secret: Option<String>,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// Headers every request carries, in order, after `Content-Type`,
    /// which one of the same name replaces: Python's `headers` dict.
    pub headers: Vec<(String, String)>,
}

impl HttpProviderConfig {
    /// The configuration of the webhook at `webhook_url`, with Python's
    /// defaults: no secret, waits of 30 and 5 seconds, no header. The URL
    /// is checked when the provider is built.
    pub fn new(webhook_url: impl Into<String>) -> Self {
        Self {
            webhook_url: webhook_url.into(),
            secret: None,
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            headers: Vec::new(),
        }
    }

    /// The configuration `form` writes, its URL's name resolved by
    /// `resolve` in place of the system's resolver: what a replay of
    /// recorded cases reads, resolving from the table they were captured
    /// with.
    ///
    /// # Errors
    ///
    /// What the JSON form refuses, in its words.
    #[cfg(any(test, feature = "replay"))]
    #[doc(hidden)]
    pub fn read_resolved_by(
        form: &Value,
        resolve: impl FnOnce(&str, u16) -> Vec<std::net::IpAddr>,
    ) -> Result<Self, String> {
        let form = Form::deserialize(form).map_err(|refused| refused.to_string())?;
        form.checked(|url| {
            let options = ValidatePublicUrlOptions::default();
            roomkit_providers_http::validate_public_url_with(url, &options, resolve)
        })
    }
}

/// The words a refused URL is said in: Python's validator's.
fn rejected(why: &str) -> String {
    format!("webhook_url rejected: {why}")
}

impl fmt::Debug for HttpProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("HttpProviderConfig")
            .field("webhook_url", &shown_url(&self.webhook_url))
            .field("secret", &self.secret.as_ref().map(|_| "hidden"))
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("headers", &names)
            .finish()
    }
}

/// `url` as `Debug` shows it: its user information, which may hold a
/// password, replaced.
fn shown_url(url: &str) -> String {
    let Ok(mut parsed) = reqwest::Url::parse(url) else {
        return "<no URL>".to_owned();
    };
    if parsed.username().is_empty() && parsed.password().is_none() {
        return url.to_owned();
    }
    // A URL with a host takes any user information.
    let _hidden = parsed.set_username("hidden");
    let _hidden = parsed.set_password(None);
    parsed.to_string()
}

/// The configuration as it is read: Python's members and its defaults. A
/// member Python does not have is ignored, as Python ignores it.
#[derive(Deserialize)]
#[serde(expecting = "a webhook configuration, as a JSON object")]
struct Form {
    webhook_url: String,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default = "thirty_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default, deserialize_with = "headers")]
    headers: Vec<(String, String)>,
}

impl Form {
    /// The configuration, its URL checked by `check`: refused in Python's
    /// words.
    fn checked(
        self,
        check: impl FnOnce(&str) -> Result<&str, String>,
    ) -> Result<HttpProviderConfig, String> {
        check(&self.webhook_url).map_err(|why| rejected(&why))?;
        Ok(HttpProviderConfig {
            webhook_url: self.webhook_url,
            secret: self.secret,
            timeout: self.timeout,
            connect_timeout: self.connect_timeout,
            headers: self.headers,
        })
    }
}

impl<'de> Deserialize<'de> for HttpProviderConfig {
    /// Reads the configuration and checks its URL as Python's validator
    /// does, resolving its name by the system's resolver: the call blocks
    /// its thread until the resolver answers.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        let options = ValidatePublicUrlOptions::default();
        form.checked(|url| roomkit_providers_http::validate_public_url(url, &options))
            .map_err(D::Error::custom)
    }
}

fn thirty_seconds() -> Duration {
    Duration::from_secs(30)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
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

/// Reads the headers, a JSON object of texts, in the order written.
fn headers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<(String, String)>, D::Error> {
    let written = serde_json::Map::<String, Value>::deserialize(deserializer)?;
    written
        .into_iter()
        .map(|(name, value)| match value {
            Value::String(value) => Ok((name, value)),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_) => Err(D::Error::custom(format!("the header {name} is no text"))),
        })
        .collect()
}

/// How a secret is written in a configuration's JSON form: pydantic's
/// `SecretStr` in `model_dump(mode="json")`.
const MASK: &str = "**********";

/// The headers as Python's dump writes them: an object, in order.
struct Written<'a>(&'a [(String, String)]);

impl Serialize for Written<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in self.0 {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

/// The configuration as it is written: Python's `model_dump(mode="json")`,
/// the secret masked, durations in seconds.
#[derive(Serialize)]
struct Dumped<'a> {
    webhook_url: &'a str,
    secret: Option<&'a str>,
    timeout: f64,
    connect_timeout: f64,
    headers: Written<'a>,
}

impl Serialize for HttpProviderConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Dumped {
            webhook_url: &self.webhook_url,
            secret: self.secret.as_ref().map(|_| MASK),
            timeout: self.timeout.as_secs_f64(),
            connect_timeout: self.connect_timeout.as_secs_f64(),
            headers: Written(&self.headers),
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Python's `HTTPProviderConfig(...).model_dump(mode="json")`, the
    /// secret masked, and read back with Python's defaults, an address
    /// judged as it is written.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_secret() {
        let config = HttpProviderConfig {
            secret: Some("placeholder-not-a-secret".to_owned()),
            headers: vec![("Authorization".to_owned(), "Bearer placeholder".to_owned())],
            ..HttpProviderConfig::new("https://93.184.216.34/hook")
        };
        let written = serde_json::to_value(&config).unwrap();
        let dumped = json!({
            "webhook_url": "https://93.184.216.34/hook",
            "secret": "**********",
            "timeout": 30.0,
            "connect_timeout": 5.0,
            "headers": {"Authorization": "Bearer placeholder"},
        });
        assert_eq!(written.to_string(), dumped.to_string());
        let shown = format!("{config:?}");
        assert!(!shown.contains("not-a-secret") && !shown.contains("Bearer"));
        let credentials = HttpProviderConfig::new("https://user:pa55word@93.184.216.34/hook");
        let shown = format!("{credentials:?}");
        assert!(!shown.contains("pa55word") && shown.contains("hidden@93.184.216.34"));
        let read: HttpProviderConfig =
            serde_json::from_value(json!({"webhook_url": "https://93.184.216.34/hook"})).unwrap();
        assert_eq!(read, HttpProviderConfig::new("https://93.184.216.34/hook"));
    }

    /// Python: a URL to this machine is refused when the configuration is
    /// built, in its validator's words.
    #[test]
    fn a_url_to_this_machine_is_refused_in_python_s_words() {
        let refused = serde_json::from_value::<HttpProviderConfig>(
            json!({"webhook_url": "http://127.0.0.1:8080/hook"}),
        )
        .unwrap_err();
        assert!(
            refused
                .to_string()
                .starts_with("webhook_url rejected: URL host '127.0.0.1'"),
            "{refused}"
        );
    }
}
