//! SendGrid's email provider: Python's `SendGridProvider`, on SendGrid's
//! v3 Mail Send API (`POST /v3/mail/send`), on the shared client.
//!
//! A message is one request, tried once. SendGrid's answer is read as
//! Python reads it: any success takes the message, under the id
//! `X-Message-Id` names; any other status, and a request that got no
//! answer, is a failed result in Python's words, never an error. Each
//! answer, a refusal among them, records how long its request took
//! (`roomkit.delivery.send_ms`), a request that got none records nothing.

use std::sync::Arc;
use std::time::Instant;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::ChannelError;
use roomkit::providers::email::{EmailProvider, SendOptions};
use roomkit_ai::ProviderError;
use roomkit_core::model::{Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{self, email_body, record_send_ms};
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Answered, Call, Client, Exit, Failure, Settings, Timeouts, tried_again,
};
use serde_json::{Map, Value, json};

use crate::SendGridConfig;

/// The name of the provider's failures.
const PROVIDER: &str = "sendgrid";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "SendGridProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// SendGrid's email provider: Python's `SendGridProvider`.
#[derive(Clone)]
pub struct SendGrid {
    config: Arc<SendGridConfig>,
    mail_send: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for SendGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SendGrid")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl SendGrid {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), a key that can go in no header, or a client
    /// that could not be built.
    pub fn new(config: SendGridConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: SendGridConfig) -> Result<Self, Failure> {
        let base_url = roomkit_providers_http::validate_api_base_url(&config.base_url)
            .map_err(Failure::before_request)?;
        let mail_send = reqwest::Url::parse(base_url)
            .map_err(|_| Failure::unbuilt("its base URL is no URL the client sends to"))?;
        let headers = headers_of(&config)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::sendgrid"),
        };
        let client = Client::new(settings)?;
        let exit = client.exit(PROVIDER, [config.api_key.clone()], [], &mail_send);
        Ok(Self {
            config: Arc::new(config),
            mail_send,
            headers,
            client,
            exit: Arc::new(exit),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.mail_send], address);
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
        let moved = roomkit_providers_client::replayed_at([&mut self.mail_send], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }
}

impl EmailProvider for SendGrid {
    fn name(&self) -> &str {
        NAME
    }

    /// Sends `event` to `to`: Python's `send(event, to, from_, subject)`.
    /// The sender is `options.from_`, the configuration's when it is `None`
    /// or empty; the subject `options.subject`, empty when `None`.
    ///
    /// An event with nothing to send (no text, no rich text) sends no
    /// request: its result says `empty_message`. The send never fails: a
    /// refusal and a request that got no answer are results.
    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        Ok(self.sent(event, to, options).await)
    }
}

impl SendGrid {
    /// The result of sending `event` to `to` with `options`.
    async fn sent(&self, event: &RoomEvent, to: &str, options: SendOptions) -> ProviderResult {
        let (text, html) = email_body(&event.content);
        if text.is_empty() && html.is_empty() {
            return delivery::final_refusal("empty_message");
        }
        let from = options.from_.as_deref().filter(|from| !from.is_empty());
        let from = from.unwrap_or(&self.config.from_email);
        let subject = options.subject.as_deref().unwrap_or_default();
        let mail = mail_of(&self.config, to, from, subject, &text, &html);
        // A JSON value always writes.
        let body = serde_json::to_vec(&mail).unwrap_or_default();
        let call = Call {
            url: &self.mail_send,
            headers: &self.headers,
            body: Some(&body),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return delivery::unanswered(&self.exit, &failure),
        };
        record_send_ms(NAME, started);
        if (200..300).contains(&answered.status) {
            accepted(&answered)
        } else {
            delivery::refused(&self.exit, &answered, Some(first_error))
        }
    }
}

/// The headers every request carries: the key as a bearer, the body's
/// type, and what httpx accepts by default.
fn headers_of(config: &SendGridConfig) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    let bearer = HeaderValue::from_str(&format!("Bearer {}", config.api_key));
    let mut bearer = bearer.map_err(|_| Failure::unbuilt("its key cannot go in a header"))?;
    bearer.set_sensitive(true);
    headers.insert(AUTHORIZATION, bearer);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// The body of a message, as Python's provider writes it: the recipient,
/// the sender (named when the configuration names it), the subject, and
/// the text then the HTML, each one that is no empty text.
fn mail_of(
    config: &SendGridConfig,
    to: &str,
    from: &str,
    subject: &str,
    text: &str,
    html: &str,
) -> Value {
    let mut sender = Map::new();
    sender.insert("email".to_owned(), from.into());
    if let Some(name) = config.from_name.as_deref().filter(|name| !name.is_empty()) {
        sender.insert("name".to_owned(), name.into());
    }
    let parts = [("text/plain", text), ("text/html", html)];
    let content: Vec<Value> = parts
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(kind, value)| json!({ "type": kind, "value": value }))
        .collect();
    json!({
        "personalizations": [{ "to": [{ "email": to }] }],
        "from": sender,
        "subject": subject,
        "content": content,
    })
}

/// The result of a message SendGrid took: its id, the `X-Message-Id` it
/// named.
fn accepted(answered: &Answered) -> ProviderResult {
    ProviderResult {
        provider_message_id: header_text(&answered.headers, "x-message-id"),
        ..ProviderResult::new(true)
    }
}

/// A header's text as httpx reads it: every value it has, joined by `, `,
/// each read as ASCII, else UTF-8, else Latin-1.
fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    let values: Vec<String> = headers
        .get_all(name)
        .iter()
        .map(|value| {
            let bytes = value.as_bytes();
            std::str::from_utf8(bytes).map_or_else(
                |_| bytes.iter().map(|byte| char::from(*byte)).collect(),
                str::to_owned,
            )
        })
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

/// What a refusal of status 400 states, as Python's `parse_sendgrid_error`
/// reads it: the message of its first error, when that is a text that is
/// not empty.
fn first_error(body: &Value) -> Option<(String, Metadata)> {
    let first = body.as_object()?.get("errors")?.as_array()?.first()?;
    let message = first.as_object()?.get("message")?.as_str()?;
    (!message.is_empty()).then(|| (message.to_owned(), Metadata::new()))
}

/// The failure of an answer the client reads as a refusal: never used,
/// since the provider reads every answer itself ([`Client::answer`]).
fn refused(status: u16, _body: &[u8]) -> Failure {
    Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
}
