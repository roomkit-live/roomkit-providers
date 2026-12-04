//! Facebook's Messenger provider: Python's `FacebookMessengerProvider`, on
//! the Messenger Platform's Send API (`POST <base>/<version>/me/messages`,
//! JSON, the page's access token as a bearer), on the shared client.
//!
//! A message is one request, tried once: the recipient, the messaging type
//! `RESPONSE` and the content's body as its text; a content with no body
//! (a picture, a composite, a location) sends nothing, as Python's. An
//! answer of success is read as Python reads it: the JSON object the Send
//! API answers, whose `message_id` is the message's. Any other status is a
//! failed result as Python's reads the Graph API's error, `graph_<code>`
//! and its message, `http_<status>` where the body does not read; a request
//! that got no answer is a failed result in Python's words. An answer of
//! success read as JSON records how long its request took
//! (`roomkit.delivery.send_ms`), as Python's does.

use std::sync::Arc;
use std::time::Instant;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::providers::messenger::MessengerProvider;
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{EventContent, Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{
    self, json_of, python_str, record_send_ms, refused_as_said,
};
use roomkit_providers_client::failure::{own, past_mark};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Answered, Call, Client, Exit, Failure, Settings, Timeouts, tried_again,
};
use serde_json::{Value, json};

use crate::MessengerConfig;
use crate::signature::verify_messenger_signature;

/// The name of the provider's failures.
const PROVIDER: &str = "messenger";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "FacebookMessengerProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The words a signature check is refused in without an app secret:
/// Python's `ValueError`.
const NO_APP_SECRET: &str =
    "app_secret must be provided in MessengerConfig for signature verification";

/// Facebook's Messenger provider: Python's `FacebookMessengerProvider`.
#[derive(Clone)]
pub struct FacebookMessenger {
    config: Arc<MessengerConfig>,
    messages: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for FacebookMessenger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FacebookMessenger")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl FacebookMessenger {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), a version that makes no URL, or a client that
    /// could not be built.
    pub fn new(config: MessengerConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: MessengerConfig) -> Result<Self, Failure> {
        roomkit_providers_http::validate_api_base_url(&config.api_base_url)
            .map_err(Failure::before_request)?;
        let messages = reqwest::Url::parse(&config.base_url())
            .map_err(|_| Failure::unbuilt("its Send API endpoint is no URL the client sends to"))?;
        let bearer = format!("Bearer {}", config.page_access_token);
        let headers = headers_of(&bearer)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::messenger"),
        };
        let client = Client::new(settings)?;
        let keys = [config.page_access_token.clone()];
        let exit = client.exit(PROVIDER, keys, [bearer.as_str()], &messages);
        Ok(Self {
            config: Arc::new(config),
            messages,
            headers,
            client,
            exit: Arc::new(exit),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.messages], address);
        assert!(moved, "the endpoint is pointed at the fake");
    }

    /// The provider as a replay of recorded cases drives it, outside this
    /// crate's tests: its requests go to `fake`, a local fake of its
    /// endpoint, over plain HTTP, to the path they had.
    ///
    /// # Errors
    ///
    /// A `fake` that is no loopback address: a replay sends nothing off the
    /// machine.
    #[cfg(feature = "replay")]
    #[doc(hidden)]
    pub fn replaying(mut self, fake: std::net::SocketAddr) -> Result<Self, ProviderError> {
        let moved = roomkit_providers_client::replayed_at([&mut self.messages], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }
}

impl MessengerProvider for FacebookMessenger {
    fn name(&self) -> &str {
        NAME
    }

    /// Sends `event` to the Messenger user `to`: Python's `send(event,
    /// to)`. An event with no body to send sends no request: its result
    /// says `empty_message`.
    ///
    /// # Errors
    ///
    /// An answer of success Python cannot read: one that is no JSON, no
    /// JSON object, or whose `message_id` is neither a text nor `null`.
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        let sent = self.sent(event, to).await;
        sent.map_err(ChannelError::from)
    }

    /// Whether Facebook signed a webhook: Python's
    /// `verify_signature(payload, signature)`. `signature` is the request's
    /// `X-Hub-Signature-256`: `sha256=` then the HMAC-SHA256 of `payload`,
    /// keyed by the app secret, in lower-case hexadecimal, compared in
    /// constant time. Anything else is `false`.
    ///
    /// # Errors
    ///
    /// A configuration with no app secret, or an empty one: Python's
    /// `ValueError`, in its words; and a signature with a character beyond
    /// ASCII after its prefix: Python's `TypeError` (its
    /// `hmac.compare_digest` compares no such text).
    fn verify_signature(&self, payload: &[u8], signature: &str) -> Result<bool, ChannelError> {
        let secret = self.config.app_secret.as_deref().unwrap_or_default();
        if secret.is_empty() {
            return Err(ChannelError::from(RoomKitError::Value(
                NO_APP_SECRET.to_owned(),
            )));
        }
        let verified = verify_messenger_signature(payload, signature, secret);
        verified.map_err(ChannelError::from)
    }
}

impl FacebookMessenger {
    /// The result of sending `event` to `to`, or the error of an answer of
    /// success Python cannot read.
    async fn sent(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ProviderError> {
        let text = body_of(&event.content);
        if text.is_empty() {
            return Ok(delivery::final_refusal("empty_message"));
        }
        let message = json!({
            "recipient": {"id": to},
            "messaging_type": "RESPONSE",
            "message": {"text": text},
        });
        let body = serde_json::to_vec(&message).unwrap_or_default();
        let call = Call {
            url: &self.messages,
            headers: &self.headers,
            body: Some(&body),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return Ok(delivery::unanswered(&self.exit, &failure)),
        };
        if !(200..300).contains(&answered.status) {
            return Ok(graph_refused(&self.exit, &answered));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("the Send API's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        let sent = result_of(&answer)?;
        Ok(delivery::fully_sent(&[sent]))
    }
}

/// The text a content sends, as Python's `extract_event_text` reads it:
/// the body of a text, a rich text, a system message or a template that
/// has one; nothing for any other content.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the content is non-exhaustive: one of no body, now or added later, sends nothing, \
              as Python's reads no body"
)]
fn body_of(content: &EventContent) -> &str {
    match content {
        EventContent::Text(text) => &text.body,
        EventContent::Rich(rich) => &rich.body,
        EventContent::System(system) => &system.body,
        EventContent::Template(template) => template.body.as_deref().unwrap_or_default(),
        _ => "",
    }
}

/// The headers every request carries: the token as a bearer, the body's
/// type, and what httpx accepts by default.
fn headers_of(bearer: &str) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    let credentials = HeaderValue::from_str(bearer);
    let mut credentials =
        credentials.map_err(|_| Failure::unbuilt("its access token cannot go in a header"))?;
    credentials.set_sensitive(true);
    headers.insert(AUTHORIZATION, credentials);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// The result of an answer whose status is no success, as Python's
/// `_parse_error` reads the Graph API's error: `graph_<code>`, the error's
/// `code` as Python's `str` writes it (the status where it names none), and
/// its `message` (an empty text for none) in the result's data; for a body
/// Python's reader fails on (no JSON object, an error that is no object),
/// `http_<status>`. What the server said is handed on without the token.
fn graph_refused(exit: &Exit, answered: &Answered) -> ProviderResult {
    let status = answered.status;
    let Some(Value::Object(body)) = json_of(&answered.body) else {
        return delivery::failed(format!("http_{status}"));
    };
    let empty = serde_json::Map::new();
    let error = match body.get("error") {
        None => &empty,
        Some(Value::Object(error)) => error,
        Some(_) => return delivery::failed(format!("http_{status}")),
    };
    let code = error
        .get("code")
        .map_or_else(|| status.to_string(), python_str);
    let message = error
        .get("message")
        .cloned()
        .unwrap_or_else(|| Value::from(""));
    let data = Metadata::from_iter([("message".to_owned(), message)]);
    refused_as_said(exit, &format!("graph_{code}"), data)
}

/// The result an answer of success says, as Python reads it: the message
/// the Send API took, under its `message_id`.
fn result_of(answer: &Value) -> Result<ProviderResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("the Send API's answer is no JSON object"));
    };
    let id = match answer.get("message_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(unread("the Send API's message_id is no text")),
    };
    Ok(ProviderResult {
        provider_message_id: id,
        ..ProviderResult::new(true)
    })
}

/// The error of an answer of success the provider cannot read: final.
fn unread(message: &str) -> ProviderError {
    let options = ProviderErrorOptions {
        provider: PROVIDER.to_owned(),
        ..ProviderErrorOptions::default()
    };
    ProviderError::new(message.to_owned(), options)
}

/// The failure of an answer the client reads as a refusal: never used,
/// since the provider reads every answer itself ([`Client::answer`]).
fn refused(status: u16, _body: &[u8]) -> Failure {
    Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
}
