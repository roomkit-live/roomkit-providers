//! The Bot Framework connector a conversation's service URL serves:
//! botbuilder's `ConnectorClient`, on msrest and `requests`, as its
//! requests reach the wire.
//!
//! A call carries the bot's token, asked of Microsoft Entra once for the
//! call as MSAL asks it ([`roomkit_auth::MicrosoftEntra`]), `Accept:
//! application/json`, and its JSON body as `application/json;
//! charset=utf-8`. It waits 100 seconds at most to connect and for each
//! read, msrest's. It is tried as urllib3 tries it under msrest's policy:
//! up to three times more, after 0, 1.6 then 3.2 seconds, when no
//! connection was made; a `GET` also when its answer was lost, or its
//! status is one msrest tries again (408, 500, 502 to 504, 506 and above),
//! after what its `Retry-After` says when it says a number of seconds. A
//! `POST` that may have reached the connector is never sent twice.
//!
//! What gives no answer fails in Python's words where the port can say
//! them: the token's failures as botbuilder and MSAL word them; urllib3's
//! own words for a transport are not repeated.

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER};
use roomkit_auth::{EntraApplication, EntraCertificate, EntraError, MicrosoftEntra};
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Answered, Call, Client, Failure, Settings, Timeouts, USER_AGENT, tried_again,
};
use serde_json::Value;

use crate::TeamsConfig;

/// How long a call waits to connect and for each read: msrest's.
const TIMEOUT: Duration = Duration::from_secs(100);

/// How many times more a call is tried at most: msrest's policy.
const RETRIES: i32 = 3;

/// urllib3's backoff factor under msrest's policy, in seconds.
const BACKOFF_FACTOR: f64 = 0.8;

/// urllib3's longest backoff, in seconds.
const BACKOFF_MAX: f64 = 120.0;

/// The scope of the bot's token.
const SCOPE: &str = "https://api.botframework.com/.default";

/// The tenant of a bot of every tenant: botbuilder's
/// `DEFAULT_CHANNEL_AUTH_TENANT`.
const BOTFRAMEWORK: &str = "botframework.com";

/// Each try is one request: the connector's own policy decides the next.
const ONE_TRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// Why a call gave no answer an operation reads: the class of what Python
/// raises, and the words a send gives back.
#[derive(Debug)]
pub(crate) struct CallFailed {
    pub(crate) class: &'static str,
    pub(crate) words: String,
}

impl CallFailed {
    /// A failure Python raises as an instance of `class`, in `words`.
    pub(crate) fn of(class: &'static str, words: impl Into<String>) -> Self {
        Self {
            class,
            words: words.into(),
        }
    }

    /// The failure as the error a call that raises gives.
    pub(crate) fn raised(self) -> roomkit::ChannelError {
        crate::reference::raised(self.class, self.words)
    }
}

/// The connector of every conversation, with the bot's identity.
#[derive(Clone, Debug)]
pub(crate) struct Connector {
    client: Client,
    entra: MicrosoftEntra,
    /// Where a test or a replay serves the connector, over plain HTTP.
    fake: Option<std::net::SocketAddr>,
}

impl Connector {
    /// The connector of the bot `config` configures.
    ///
    /// # Errors
    ///
    /// A certificate that cannot sign, or a tenant that makes no URL.
    pub(crate) fn of(config: &TeamsConfig) -> Result<Self, Failure> {
        let settings = Settings {
            timeouts: Timeouts::new(TIMEOUT, TIMEOUT)?,
            max_retries: 0,
            retry: ONE_TRY,
            refused: |status, _| {
                Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
            },
            tried_again: tried_again!("roomkit::providers::teams"),
        };
        let entra = entra_of(config)
            .map_err(|error| Failure::before_request(format!("the bot's identity: {error}")))?;
        Ok(Self {
            client: Client::new(settings)?,
            entra,
            fake: None,
        })
    }

    /// The connector as a test or a replay drives it: every call and every
    /// request of the bot's token sent to `fake`, over plain HTTP, each to
    /// its path; the clock, the waits and the minted ids `pace` and `ids`
    /// give.
    #[cfg(test)]
    pub(crate) fn faked(
        mut self,
        fake: std::net::SocketAddr,
        pace: roomkit_providers_client::Pace,
        ids: std::sync::Arc<dyn Fn() -> String + Send + Sync>,
    ) -> Option<Self> {
        let mut probe = reqwest::Url::parse("https://login.microsoftonline.com/").ok()?;
        if !self.client.pointed_at([&mut probe], fake) {
            return None;
        }
        self.client.set_pace(pace.clone());
        let auth_pace = roomkit_auth::Pace {
            now: pace.now,
            wait: std::sync::Arc::new(move |wait| (pace.wait)(wait)),
        };
        self.entra = self
            .entra
            .replaying(&format!("http://{fake}"), auth_pace, ids)
            .ok()?;
        self.fake = Some(fake);
        Some(self)
    }

    /// What the connector answers `url`: a `POST` of `body`, or a `GET`.
    ///
    /// # Errors
    ///
    /// The bot's token that cannot be had, a call that got no answer after
    /// its tries, or a `GET` answered a status msrest tries again past its
    /// last try.
    pub(crate) async fn called(
        &self,
        url: &reqwest::Url,
        body: Option<&Value>,
    ) -> Result<Answered, CallFailed> {
        let token = self.entra.access_token().await;
        let token = token.map_err(|error| token_failed(&error, self.entra.authority()))?;
        let headers = headers_of(token.expose_secret(), body.is_some())?;
        let body = body.map(Value::to_string);
        let mut url = url.clone();
        if let Some(fake) = self.fake {
            moved(&mut url, fake)?;
        }
        let call = Call {
            url: &url,
            headers: &headers,
            body: body.as_deref().map(str::as_bytes),
            token: None,
        };
        self.tried(call).await
    }

    /// `call`, tried as urllib3 tries it.
    async fn tried(&self, call: Call<'_>) -> Result<Answered, CallFailed> {
        let get = call.body.is_none();
        let mut tries = Tries::default();
        loop {
            let lost = match self.client.answer(call).await {
                Ok(answered) if get && msrest_retries(answered.status) => Lost::Status(answered),
                Ok(answered) => return Ok(answered),
                Err(failure) => {
                    let unsent = failure
                        .transport_of()
                        .is_some_and(|transport| transport.unsent);
                    let timed_out = failure
                        .transport_of()
                        .is_some_and(|transport| transport.timed_out);
                    Lost::Transport { unsent, timed_out }
                }
            };
            let wait = tries
                .again(&lost, get)
                .ok_or_else(|| CallFailed::of("ClientRequestError", given_up(&lost)))?;
            (self.client.pace().wait)(wait).await;
        }
    }
}

/// What a try lost.
enum Lost {
    /// No answer: none sent, or none read in time.
    Transport { unsent: bool, timed_out: bool },
    /// An answer whose status msrest tries again.
    Status(Answered),
}

/// urllib3's counts of the tries left under msrest's policy.
struct Tries {
    total: i32,
    connect: i32,
    read: i32,
    /// The tries that failed so far.
    failed: i32,
}

impl Default for Tries {
    fn default() -> Self {
        Self {
            total: RETRIES,
            connect: RETRIES,
            read: RETRIES,
            failed: 0,
        }
    }
}

impl Tries {
    /// The wait before another try after `lost`, none when urllib3 gives
    /// up: a `POST` whose answer was lost is never tried again.
    fn again(&mut self, lost: &Lost, get: bool) -> Option<Duration> {
        match lost {
            Lost::Transport { unsent: true, .. } => self.connect -= 1,
            Lost::Transport { .. } if !get => return None,
            Lost::Transport { .. } => self.read -= 1,
            Lost::Status(_) => {}
        }
        self.total -= 1;
        self.failed += 1;
        if self.total < 0 || self.connect < 0 || self.read < 0 {
            return None;
        }
        let asked = match lost {
            Lost::Status(answered) => retry_after(&answered.headers),
            Lost::Transport { .. } => None,
        };
        let seconds = asked.unwrap_or_else(|| backoff(self.failed));
        Some(Duration::from_secs_f64(seconds))
    }
}

/// urllib3's backoff after `failed` failed tries in a row: none after the
/// first.
fn backoff(failed: i32) -> f64 {
    if failed <= 1 {
        return 0.0;
    }
    (BACKOFF_FACTOR * 2.0_f64.powi(failed - 1)).min(BACKOFF_MAX)
}

/// The seconds `Retry-After` asks, when it says a whole number of them
/// above zero.
fn retry_after(headers: &HeaderMap) -> Option<f64> {
    let text = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    let seconds: u32 = text.parse().ok()?;
    (seconds > 0).then_some(f64::from(seconds))
}

/// Whether msrest tries a `GET` again after `status`: every status but
/// those below 500 other than 408, and 501 and 505.
fn msrest_retries(status: u16) -> bool {
    (status == 408 || status >= 500) && status != 501 && status != 505 && status < 999
}

/// What a call that urllib3 gave up on fails with: msrest's class of it,
/// in the port's own words, urllib3's not being repeated.
fn given_up(lost: &Lost) -> String {
    let (class, said) = match lost {
        Lost::Status(answered) => (
            "RetryError",
            format!("too many {} error responses", answered.status),
        ),
        Lost::Transport {
            timed_out: true,
            unsent: false,
        } => (
            "ReadTimeout",
            "the connector did not answer in time".to_owned(),
        ),
        Lost::Transport { .. } => (
            "ConnectionError",
            "the connection to the connector failed".to_owned(),
        ),
    };
    format!("Error occurred in request., {class}: {said}")
}

/// `url` sent to `fake` instead, over plain HTTP, to its path.
fn moved(url: &mut reqwest::Url, fake: std::net::SocketAddr) -> Result<(), CallFailed> {
    let moved = url.set_scheme("http").is_ok()
        && url.set_ip_host(fake.ip()).is_ok()
        && url.set_port(Some(fake.port())).is_ok();
    moved
        .then_some(())
        .ok_or_else(|| CallFailed::of("ValueError", "the URL is not moved to the fake"))
}

/// The headers of a call carrying `token`, and a JSON body when `posted`.
fn headers_of(token: &str, posted: bool) -> Result<HeaderMap, CallFailed> {
    let mut headers = HeaderMap::new();
    let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| CallFailed::of("ValueError", "the bot's token is no header value"))?;
    bearer.set_sensitive(true);
    headers.insert(AUTHORIZATION, bearer);
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    if posted {
        let json = HeaderValue::from_static("application/json; charset=utf-8");
        headers.insert(CONTENT_TYPE, json);
    }
    Ok(headers)
}

/// The identity of the bot `config` configures: its secret, else its
/// certificate; the tenant botbuilder asks of.
fn entra_of(config: &TeamsConfig) -> Result<MicrosoftEntra, EntraError> {
    let tenant = if config.tenant_id == "common" {
        BOTFRAMEWORK
    } else {
        &config.tenant_id
    };
    let application = EntraApplication {
        client_id: &config.app_id,
        tenant,
        scope: SCOPE,
    };
    if let Some(secret) = &config.app_password {
        return MicrosoftEntra::client_secret(application, secret, USER_AGENT);
    }
    let (Some(thumbprint), Some(private_key)) = (
        &config.certificate_thumbprint,
        &config.certificate_private_key,
    ) else {
        return Err(EntraError::Configuration);
    };
    let certificate = EntraCertificate {
        thumbprint,
        private_key,
        public_certificate: config.certificate_public.as_deref(),
    };
    MicrosoftEntra::certificate(application, certificate, USER_AGENT)
}

/// A failed token in Python's words: botbuilder's for a refusal, MSAL's
/// for an OpenID configuration that cannot be read; the port's own where
/// no answer came.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the error is non-exhaustive: one Python has no words for, now or added later, \
              says its own"
)]
fn token_failed(error: &EntraError, authority: &str) -> CallFailed {
    let class = match error {
        EntraError::Refused { .. } => "PermissionError",
        EntraError::NoAuthorityConfiguration => "ValueError",
        EntraError::MissingEndpoint(_) => "KeyError",
        EntraError::Status(_) => "MsalServiceError",
        _ => "ConnectionError",
    };
    CallFailed::of(class, token_words(error, authority))
}

/// The words of a failed token, as [`token_failed`] gives them.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the error is non-exhaustive: one Python has no words for, now or added later, \
              says its own"
)]
fn token_words(error: &EntraError, authority: &str) -> String {
    match error {
        EntraError::Refused { error, description } => format!(
            "Failed to get access token with error: {}, error_description: {}",
            error.as_deref().unwrap_or("Unknown error"),
            description
                .as_deref()
                .unwrap_or("Unknown error description")
        ),
        EntraError::NoAuthorityConfiguration => format!(
            "Unable to get authority configuration for {authority}. Authority would typically \
             be in a format of https://login.microsoftonline.com/your_tenant or \
             https://tenant_name.ciamlogin.com or \
             https://tenant_name.b2clogin.com/tenant.onmicrosoft.com/policy.  Also please \
             double check your tenant name or GUID is correct."
        ),
        EntraError::MissingEndpoint(named) => format!("'{named}'"),
        EntraError::Status(status) => format!("HTTP Error: {status}"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // urllib3 2.8: Retry(total=3, backoff_factor=0.8).get_backoff_time()
    // after one, two and three failed tries.
    #[test]
    fn the_backoff_is_urllib3_s() {
        assert_eq!([1, 2, 3].map(backoff), [0.0, 1.6, 3.2]);
    }

    // A connection never made is tried again three times, a POST too,
    // after urllib3's waits; then the call fails in msrest's class.
    #[tokio::test]
    async fn a_refused_connection_is_tried_again_as_urllib3_tries_it() {
        use roomkit_providers_client::harness::fake::{Fake, Reply};
        let configuration = serde_json::json!({
            "token_endpoint": "https://login.microsoftonline.com/t/oauth2/v2.0/token",
            "authorization_endpoint": "https://login.microsoftonline.com/t/oauth2/v2.0/authorize",
        });
        let token = serde_json::json!({"access_token": "bot-token-1", "expires_in": 3599});
        let entra = Fake::serving(vec![
            Reply::json(200, configuration.to_string()),
            Reply::json(200, token.to_string()),
        ])
        .await;
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_at = closed.local_addr().unwrap();
        drop(closed);
        let waits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = std::sync::Arc::clone(&waits);
        let pace = roomkit_providers_client::Pace {
            now: std::sync::Arc::new(|| 1_767_225_600.0),
            wait: std::sync::Arc::new(move |wait: Duration| {
                kept.lock().unwrap().push(wait.as_secs_f64());
                Box::pin(std::future::ready(()))
            }),
        };
        let config = TeamsConfig {
            app_password: Some("placeholder-not-a-secret".to_owned()),
            ..TeamsConfig::new("app-1")
        };
        let ids = std::sync::Arc::new(|| "id".to_owned());
        let mut connector = Connector::of(&config)
            .unwrap()
            .faked(entra.address, pace, ids)
            .unwrap();
        connector.fake = Some(closed_at);
        let url = reqwest::Url::parse("https://smba.example/amer/v3/conversations/c/activities/a")
            .unwrap();
        for body in [Some(serde_json::json!({"type": "message"})), None] {
            waits.lock().unwrap().clear();
            let failed = connector.called(&url, body.as_ref()).await.unwrap_err();
            assert_eq!(
                failed.words,
                "Error occurred in request., ConnectionError: the connection to the connector failed"
            );
            assert_eq!(*waits.lock().unwrap(), [0.0, 1.6, 3.2]);
        }
    }

    #[test]
    fn a_get_is_tried_again_on_msrest_s_statuses() {
        let again: Vec<u16> = (100..1000)
            .filter(|status| msrest_retries(*status))
            .take(6)
            .collect();
        assert_eq!(again, [408, 500, 502, 503, 504, 506]);
    }
}
