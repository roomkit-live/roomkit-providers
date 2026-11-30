//! What the provider is configured with: Python's `TelegramConfig`, and
//! the JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The Bot API's server.
const API_BASE_URL: &str = "https://api.telegram.org";

/// The bot's token, the webhook's secret, whether text goes as a Rich
/// Message first, and the server: Python's `TelegramConfig`, built with
/// [`TelegramConfig::new`] and struct update.
///
/// Its `Debug` never prints the token or the secret, and its JSON form
/// masks them. The token is in every request's path: the URLs it builds
/// ([`base_url`](Self::base_url), [`file_base_url`](Self::file_base_url))
/// must never reach a log.
#[derive(Clone, PartialEq, Eq)]
pub struct TelegramConfig {
    /// The bot's token, a segment of each request's path.
    pub bot_token: String,
    /// The secret Telegram echoes in a webhook's
    /// `X-Telegram-Bot-Api-Secret-Token`, which the provider checks;
    /// without one, the check is refused until a webhook is registered
    /// with one.
    pub webhook_secret: Option<String>,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// Whether a text is sent as a Bot API 10.1 Rich Message first
    /// (`sendRichMessage`). This port sends it with entities either way, as
    /// Python does where the Rich Message's formatter fails: the Rich
    /// Message is not ported yet.
    pub rich_messages: bool,
    /// The Bot API's server unless given. Another one (a self-hosted Bot
    /// API server, a local fake under test) must be HTTPS, or HTTP on this
    /// machine only: the token rides every request. The provider refuses
    /// any other.
    pub api_base_url: String,
}

impl TelegramConfig {
    /// The configuration of the bot whose token is `bot_token`, with
    /// Python's defaults.
    pub fn new(bot_token: impl Into<String>) -> Self {
        Self {
            bot_token: bot_token.into(),
            webhook_secret: None,
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            rich_messages: false,
            api_base_url: API_BASE_URL.to_owned(),
        }
    }

    /// Where the Bot API's methods are answered, Python's `base_url`: the
    /// server without its trailing slashes (which Python's validator
    /// drops), then `/bot` and the token. It holds the token.
    #[must_use]
    pub fn base_url(&self) -> String {
        let server = self.api_base_url.trim_end_matches('/');
        format!("{server}/bot{}", self.bot_token)
    }

    /// Where a file `getFile` resolved is downloaded from, Python's
    /// `file_base_url`: the server, then `/file/bot` and the token. It
    /// holds the token.
    #[must_use]
    pub fn file_base_url(&self) -> String {
        let server = self.api_base_url.trim_end_matches('/');
        format!("{server}/file/bot{}", self.bot_token)
    }
}

impl fmt::Debug for TelegramConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = |secret: &str| if secret.is_empty() { "none" } else { "hidden" };
        f.debug_struct("TelegramConfig")
            .field("bot_token", &shown(&self.bot_token))
            .field("webhook_secret", &self.webhook_secret.as_deref().map(shown))
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("rich_messages", &self.rich_messages)
            .field("api_base_url", &self.api_base_url)
            .finish()
    }
}

/// The configuration as it is read: Python's members, its defaults, its
/// base URL checked as its validator checks it and kept without its
/// trailing slashes. A member Python does not have is ignored, as Python
/// ignores it.
#[derive(Deserialize)]
#[serde(expecting = "a Telegram configuration, as a JSON object")]
struct Form {
    bot_token: String,
    #[serde(default)]
    webhook_secret: Option<String>,
    #[serde(default = "thirty_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default)]
    rich_messages: bool,
    #[serde(default = "api_base_url", deserialize_with = "base_url")]
    api_base_url: String,
}

impl<'de> Deserialize<'de> for TelegramConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            bot_token: form.bot_token,
            webhook_secret: form.webhook_secret,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            rich_messages: form.rich_messages,
            api_base_url: form.api_base_url,
        })
    }
}

fn api_base_url() -> String {
    API_BASE_URL.to_owned()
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
    bot_token: &'a str,
    webhook_secret: Option<&'a str>,
    timeout: f64,
    connect_timeout: f64,
    rich_messages: bool,
    api_base_url: &'a str,
}

impl Serialize for TelegramConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            bot_token: MASK,
            webhook_secret: self.webhook_secret.as_ref().map(|_| MASK),
            timeout: self.timeout.as_secs_f64(),
            connect_timeout: self.connect_timeout.as_secs_f64(),
            rich_messages: self.rich_messages,
            api_base_url: &self.api_base_url,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Python's `TelegramConfig(...).model_dump(mode="json")`, the secrets
    /// masked, and read back with Python's defaults; `base_url` and
    /// `file_base_url` as Python writes them.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_secrets() {
        let config = TelegramConfig {
            webhook_secret: Some("placeholder-not-a-secret".to_owned()),
            ..TelegramConfig::new("placeholder-not-a-token")
        };
        let written = serde_json::to_value(&config).unwrap();
        let dumped = json!({
            "bot_token": "**********",
            "webhook_secret": "**********",
            "timeout": 30.0,
            "connect_timeout": 5.0,
            "rich_messages": false,
            "api_base_url": "https://api.telegram.org",
        });
        assert_eq!(written.to_string(), dumped.to_string());
        let shown = format!("{config:?}");
        assert!(!shown.contains("placeholder-not-a-token") && !shown.contains("not-a-secret"));
        let read: TelegramConfig = serde_json::from_value(json!({
            "bot_token": "123:abc",
            "api_base_url": "http://127.0.0.1:8081",
        }))
        .unwrap();
        assert_eq!(read.base_url(), "http://127.0.0.1:8081/bot123:abc");
        assert_eq!(
            read.file_base_url(),
            "http://127.0.0.1:8081/file/bot123:abc"
        );
        assert_eq!(read.webhook_secret, None);
    }
}
