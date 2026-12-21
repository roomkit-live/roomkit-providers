//! The generic webhook provider: Python's `WebhookHTTPProvider`, which
//! posts each event as JSON to the URL it is configured with, on the shared
//! client.
//!
//! A message is one request, tried once: the body its [`WebhookShape`]
//! builds of the event (RoomKit's envelope by default), written as Python's
//! `json.dumps` writes it, and the headers the shape builds of that body
//! (the configured ones and the body's signature by default). A content
//! with no body to send (a picture, a composite, a location) sends nothing,
//! as Python's. Any answer of success is a delivery, its id the answer's
//! `message_id` as Python reads it; it records how long its request took
//! (`roomkit.delivery.send_ms`), as Python's does. Any other status is a
//! failed result in the words of Python's `handle_http_error`; a request
//! that got no answer, a failed result in Python's words.

use std::sync::Arc;
use std::time::Instant;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use roomkit::ChannelError;
use roomkit::providers::http::HttpProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{EventContent, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{self, record_send_ms};
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Call, Client, Exit, Failure, HttpTransport, Settings, Timeouts, tried_again,
};
use roomkit_providers_http::ValidatePublicUrlOptions;

use crate::HttpProviderConfig;
use crate::answer::message_id_of;
use crate::shape::{RoomKitEnvelope, WebhookShape, python_json};

/// The name of the provider's failures.
const PROVIDER: &str = "webhook";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "WebhookHTTPProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The generic webhook provider: Python's `WebhookHTTPProvider`. `S`
/// shapes what it sends ([`WebhookShape`]), RoomKit's envelope by default.
#[derive(Clone)]
pub struct WebhookHttp<S: WebhookShape = RoomKitEnvelope> {
    config: Arc<HttpProviderConfig>,
    shape: Arc<S>,
    url: reqwest::Url,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl<S: WebhookShape> std::fmt::Debug for WebhookHttp<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookHttp")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl WebhookHttp {
    /// The provider for `config`, which sends RoomKit's envelope.
    ///
    /// # Errors
    ///
    /// A failure before any request: a URL Python's validator refuses (one
    /// that names this machine, or a host that resolves to a private,
    /// reserved or multicast address), or a client that could not be built.
    /// The URL's name is resolved by the system's resolver: the call blocks
    /// its thread until the resolver answers.
    pub fn new(config: HttpProviderConfig) -> Result<Self, ProviderError> {
        Self::with_shape(config, RoomKitEnvelope)
    }

    /// Send only through an application transport, keeping the public URL
    /// checks, request signing and response handling of [`Self::new`].
    ///
    /// # Errors
    /// As for [`Self::new`].
    pub fn with_transport(
        config: HttpProviderConfig,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, ProviderError> {
        let options = ValidatePublicUrlOptions::default();
        let checked =
            roomkit_providers_http::validate_public_url(&config.webhook_url, &options).map(|_| ());
        Self::built(config, RoomKitEnvelope, checked, Some(transport))
    }
}

impl<S: WebhookShape> WebhookHttp<S> {
    /// The provider for `config`, which sends what `shape` builds: Python's
    /// subclass of `WebhookHTTPProvider` that overrides `build_payload` or
    /// `build_headers`.
    ///
    /// # Errors
    ///
    /// As [`WebhookHttp::new`].
    pub fn with_shape(config: HttpProviderConfig, shape: S) -> Result<Self, ProviderError> {
        let options = ValidatePublicUrlOptions::default();
        let checked =
            roomkit_providers_http::validate_public_url(&config.webhook_url, &options).map(|_| ());
        Self::built(config, shape, checked, None)
    }

    /// The provider for `config`, its URL's name resolved by `resolve` in
    /// place of the system's resolver: what a replay of recorded cases
    /// builds, resolving from the table they were captured with.
    ///
    /// # Errors
    ///
    /// As [`WebhookHttp::new`].
    #[cfg(any(test, feature = "replay"))]
    #[doc(hidden)]
    pub fn with_shape_resolved_by(
        config: HttpProviderConfig,
        shape: S,
        resolve: impl FnOnce(&str, u16) -> Vec<std::net::IpAddr>,
    ) -> Result<Self, ProviderError> {
        let options = ValidatePublicUrlOptions::default();
        let checked = roomkit_providers_http::validate_public_url_with(
            &config.webhook_url,
            &options,
            resolve,
        )
        .map(|_| ());
        Self::built(config, shape, checked, None)
    }

    fn built(
        config: HttpProviderConfig,
        shape: S,
        checked: Result<(), String>,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, ProviderError> {
        let built = checked
            .map_err(|why| Failure::before_request(format!("webhook_url rejected: {why}")))
            .and_then(|()| Self::client_of(config, shape, transport));
        built.map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn client_of(
        config: HttpProviderConfig,
        shape: S,
        transport: Option<Arc<dyn HttpTransport>>,
    ) -> Result<Self, Failure> {
        let url = reqwest::Url::parse(&config.webhook_url)
            .map_err(|_| Failure::unbuilt("its webhook URL is no URL the client sends to"))?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::webhook"),
        };
        let client = match transport {
            Some(host) => Client::with_transport(settings, host)?,
            None => Client::new(settings)?,
        };
        // What a failure says leaves without the secret or a configured
        // header's value: a header may carry a token.
        let keys = config.secret.iter().cloned();
        let values = config.headers.iter().map(|(_, value)| value.as_str());
        let exit = client.exit(PROVIDER, keys, values, &url);
        Ok(Self {
            config: Arc::new(config),
            shape: Arc::new(shape),
            url,
            client,
            exit: Arc::new(exit),
        })
    }

    /// The provider's configuration: Python's `config`.
    #[must_use]
    pub fn config(&self) -> &HttpProviderConfig {
        &self.config
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.url], address);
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
        let moved = roomkit_providers_client::replayed_at([&mut self.url], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }

    /// Posts `body` with `headers` to the webhook, and reads the answer:
    /// the second half of [`send`](HttpProvider::send), once the body and
    /// the headers are built. A binding whose class builds them in its own
    /// language (Python's overridden `build_payload`) posts through it.
    #[doc(hidden)]
    pub async fn post(&self, body: &str, headers: &[(String, String)]) -> ProviderResult {
        let headers = match header_map(headers) {
            Ok(headers) => headers,
            Err(failure) => return delivery::unanswered(&self.exit, &failure),
        };
        let call = Call {
            url: &self.url,
            headers: &headers,
            body: Some(body.as_bytes()),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return delivery::unanswered(&self.exit, &failure),
        };
        if !(200..300).contains(&answered.status) {
            return delivery::refused(&self.exit, &answered, None);
        }
        record_send_ms(NAME, started);
        ProviderResult {
            provider_message_id: message_id_of(&answered.body),
            ..ProviderResult::new(true)
        }
    }

    /// The result of sending `event` for `to`: Python's `send`.
    async fn sent(&self, event: &RoomEvent, to: &str) -> ProviderResult {
        let text = body_of(&event.content);
        if text.is_empty() {
            return delivery::final_refusal("empty_message");
        }
        let payload = self.shape.build_payload(&self.config, event, to, text);
        let body = python_json(&payload);
        let headers = self.shape.build_headers(&self.config, &body);
        self.post(&body, &headers).await
    }
}

impl<S: WebhookShape> HttpProvider for WebhookHttp<S> {
    fn name(&self) -> &str {
        NAME
    }

    /// Posts `event` for the recipient `to` to the webhook: Python's
    /// `send(event, to)`. An event with no body to send sends no request:
    /// its result says `empty_message`. Every outcome is a result, an
    /// answer of success whatever its body says.
    async fn send(&self, event: &RoomEvent, to: &str) -> Result<ProviderResult, ChannelError> {
        Ok(self.sent(event, to).await)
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

/// The headers of a request as httpx sends the dict `headers`; what httpx
/// sends by itself, `Accept: */*` unless the dict names one, the client
/// sends too. Two keys of the dict that differ by their case alone are one
/// header to HTTP: httpx sends both lines, which a reader joins as
/// `<first>, <second>`; they are sent as that one line. A value past ASCII
/// is refused before any request, as httpx refuses to encode it.
fn header_map(headers: &[(String, String)]) -> Result<HeaderMap, Failure> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Failure::before_request(format!("{name} is no header's name")))?;
        let joined = match map.get(&name) {
            Some(held) => format!("{}, {value}", held.to_str().unwrap_or_default()),
            None => value.clone(),
        };
        let unsent =
            || Failure::before_request(format!("the {name} header's value cannot be sent"));
        if !joined.is_ascii() {
            return Err(unsent());
        }
        let value = HeaderValue::from_str(&joined).map_err(|_| unsent())?;
        map.insert(name, value);
    }
    Ok(map)
}

/// The failure of an answer the client reads as a refusal: never used,
/// since the provider reads every answer itself ([`Client::answer`]).
fn refused(status: u16, _body: &[u8]) -> Failure {
    Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
}
