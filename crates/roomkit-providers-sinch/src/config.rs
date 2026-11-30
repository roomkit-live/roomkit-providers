//! What the provider is configured with: Python's `SinchConfig`, and the
//! JSON form a binding reads it from.

use std::fmt;
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The words a region Python does not name is refused in: pydantic's of a
/// `Literal` member.
const REGIONS: &str = "Input should be 'us', 'eu', 'au', 'br' or 'ca'";

/// The region whose XMS host the provider sends to when the configuration
/// names no host: Python's `Literal["us", "eu", "au", "br", "ca"]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SinchRegion {
    /// The United States: `us.sms.api.sinch.com`.
    #[default]
    Us,
    /// Europe: `eu.sms.api.sinch.com`.
    Eu,
    /// Australia: `au.sms.api.sinch.com`.
    Au,
    /// Brazil: `br.sms.api.sinch.com`.
    Br,
    /// Canada: `ca.sms.api.sinch.com`.
    Ca,
}

impl SinchRegion {
    /// The region as Python writes it, the first label of its host.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Eu => "eu",
            Self::Au => "au",
            Self::Br => "br",
            Self::Ca => "ca",
        }
    }

    /// The region Python writes `written` as, or `None` for one it refuses:
    /// written in lower case, as Python's `Literal` compares it.
    fn read(written: &str) -> Option<Self> {
        [Self::Us, Self::Eu, Self::Au, Self::Br, Self::Ca]
            .into_iter()
            .find(|region| region.as_str() == written)
    }
}

/// Sinch's service plan, its API token, the sender and the endpoint:
/// Python's `SinchConfig`, built with [`SinchConfig::new`] and struct
/// update.
///
/// Its `Debug` never prints the token or the webhook secret, and its JSON
/// form masks them.
#[derive(Clone, PartialEq, Eq)]
pub struct SinchConfig {
    /// The service plan: a segment of the batches endpoint's path, written
    /// as it is.
    pub service_plan_id: String,
    /// The API token each request carries as a bearer.
    pub api_token: String,
    /// The number a message is sent from when its send names none.
    pub from_number: String,
    /// The region whose host the provider sends to, when `api_base_url`
    /// names none.
    pub region: SinchRegion,
    /// The secret a webhook's signature is checked with; without one, the
    /// check is refused.
    pub webhook_secret: Option<String>,
    /// The longest wait for a read or a write of an answer.
    pub timeout: Duration,
    /// The longest wait for a connection.
    pub connect_timeout: Duration,
    /// The XMS host, the region's unless given. Another one (a local fake
    /// under test) must be HTTPS, or HTTP on this machine only: the token
    /// rides every request. A configuration read from its JSON form refuses
    /// any other; [`SinchSms::new`](crate::SinchSms::new) refuses it too.
    pub api_base_url: Option<String>,
}

impl SinchConfig {
    /// The configuration of the service plan `service_plan_id`, whose API
    /// token is `api_token`, sending from `from_number`, with Python's
    /// defaults.
    pub fn new(
        service_plan_id: impl Into<String>,
        api_token: impl Into<String>,
        from_number: impl Into<String>,
    ) -> Self {
        Self {
            service_plan_id: service_plan_id.into(),
            api_token: api_token.into(),
            from_number: from_number.into(),
            region: SinchRegion::Us,
            webhook_secret: None,
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
            api_base_url: None,
        }
    }

    /// The service plan's batches endpoint, Python's `api_url`: the host
    /// (`api_base_url` without its trailing slashes, else the region's),
    /// then `/xms/v1/<service_plan_id>/batches`.
    #[must_use]
    pub fn api_url(&self) -> String {
        let host = match self.api_base_url.as_deref() {
            Some(base) if !base.is_empty() => base.trim_end_matches('/').to_owned(),
            _ => format!("https://{}.sms.api.sinch.com", self.region.as_str()),
        };
        format!("{host}/xms/v1/{}/batches", self.service_plan_id)
    }
}

impl fmt::Debug for SinchConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = |secret: &str| if secret.is_empty() { "none" } else { "hidden" };
        let webhook_secret = self.webhook_secret.as_deref().map(shown);
        f.debug_struct("SinchConfig")
            .field("service_plan_id", &self.service_plan_id)
            .field("api_token", &shown(&self.api_token))
            .field("from_number", &self.from_number)
            .field("region", &self.region)
            .field("webhook_secret", &webhook_secret)
            .field("timeout", &self.timeout)
            .field("connect_timeout", &self.connect_timeout)
            .field("api_base_url", &self.api_base_url)
            .finish()
    }
}

/// The configuration as it is read: Python's members, its defaults, its
/// region one Python names, its base URL checked as its validator checks
/// it and kept without its trailing slashes. A member Python does not have
/// is ignored, as Python ignores it.
#[derive(Deserialize)]
#[serde(expecting = "a Sinch configuration, as a JSON object")]
struct Form {
    service_plan_id: String,
    api_token: String,
    from_number: String,
    #[serde(default, deserialize_with = "region")]
    region: SinchRegion,
    #[serde(default)]
    webhook_secret: Option<String>,
    #[serde(default = "ten_seconds", deserialize_with = "seconds")]
    timeout: Duration,
    #[serde(default = "five_seconds", deserialize_with = "seconds")]
    connect_timeout: Duration,
    #[serde(default, deserialize_with = "base_url")]
    api_base_url: Option<String>,
}

impl<'de> Deserialize<'de> for SinchConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let form = Form::deserialize(deserializer)?;
        Ok(Self {
            service_plan_id: form.service_plan_id,
            api_token: form.api_token,
            from_number: form.from_number,
            region: form.region,
            webhook_secret: form.webhook_secret,
            timeout: form.timeout,
            connect_timeout: form.connect_timeout,
            api_base_url: form.api_base_url,
        })
    }
}

fn ten_seconds() -> Duration {
    Duration::from_secs(10)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

/// Reads a region as Python's `Literal` takes it: refused in pydantic's
/// words.
fn region<'de, D: Deserializer<'de>>(deserializer: D) -> Result<SinchRegion, D::Error> {
    let written = String::deserialize(deserializer)?;
    SinchRegion::read(&written).ok_or_else(|| D::Error::custom(REGIONS))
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
/// the token and the webhook secret masked, durations in seconds.
#[derive(Serialize)]
struct Written<'a> {
    service_plan_id: &'a str,
    api_token: &'a str,
    from_number: &'a str,
    region: &'a str,
    webhook_secret: Option<&'a str>,
    timeout: f64,
    connect_timeout: f64,
    api_base_url: Option<&'a str>,
}

impl Serialize for SinchConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Written {
            service_plan_id: &self.service_plan_id,
            api_token: MASK,
            from_number: &self.from_number,
            region: self.region.as_str(),
            webhook_secret: self.webhook_secret.as_ref().map(|_| MASK),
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

    /// Python's `SinchConfig(...).model_dump(mode="json")`, the secrets
    /// masked, and read back with Python's defaults.
    #[test]
    fn the_configuration_is_written_as_python_dumps_it_and_hides_its_secrets() {
        let config = SinchConfig {
            webhook_secret: Some("placeholder-not-a-secret".to_owned()),
            ..SinchConfig::new("plan", "placeholder-not-a-key", "+15145551234")
        };
        let written = serde_json::to_value(&config).unwrap();
        assert_eq!(
            written,
            json!({
                "service_plan_id": "plan",
                "api_token": "**********",
                "from_number": "+15145551234",
                "region": "us",
                "webhook_secret": "**********",
                "timeout": 10.0,
                "connect_timeout": 5.0,
                "api_base_url": null,
            })
        );
        let shown = format!("{config:?}");
        assert!(!shown.contains("placeholder-not-a-"), "{shown}");
        let read: SinchConfig = serde_json::from_value(json!({
            "service_plan_id": "plan",
            "api_token": "placeholder-not-a-key",
            "from_number": "+15145551234",
            "region": "eu",
        }))
        .unwrap();
        assert_eq!(read.region, SinchRegion::Eu);
        assert_eq!(
            read.api_url(),
            "https://eu.sms.api.sinch.com/xms/v1/plan/batches"
        );
        let refused = serde_json::from_value::<SinchConfig>(json!({
            "service_plan_id": "plan",
            "api_token": "k",
            "from_number": "+1",
            "region": "EU",
        }));
        assert!(refused.unwrap_err().to_string().contains(REGIONS));
    }
}
