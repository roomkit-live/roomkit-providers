//! Sinch's SMS provider: Python's `SinchSMSProvider`, on Sinch's XMS
//! batches API (`POST /xms/v1/<service_plan_id>/batches`, JSON, the API
//! token as a bearer), on the shared client.
//!
//! A message is one request, tried once: the sender, the recipient in a
//! list, and the text, or, for a message with pictures, an MMS
//! (`mt_media`) of the first picture's URL, every URL when there are
//! several, and the text as its caption. An answer of success is read as
//! Python reads it: the JSON object Sinch answers, whose `id` is the
//! batch's. Any other status, and a request that got no answer, is a
//! failed result in Python's words, a 400 read as Sinch words its error;
//! an answer of success Python cannot read (no JSON, no object, an `id`
//! that is no text) is the error of the send, as Python lets its reader's
//! error out. An answer of success read as JSON records how long its
//! request took (`roomkit.delivery.send_ms`), as Python's does; a refusal,
//! an answer that is no JSON and a request that got no answer record
//! nothing.

use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use ring::hmac;
use roomkit::ChannelError;
use roomkit::RoomKitError;
use roomkit::providers::sms::{SendOptions, SmsProvider, VerifySignatureOptions};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{self, media_urls, python_str, record_send_ms, sms_body};
use roomkit_providers_client::failure::{own, past_mark};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde::Serialize;
use serde_json::Value;

use crate::SinchConfig;

/// The name of the provider's failures.
const PROVIDER: &str = "sinch";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "SinchSMSProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The words a signature check is refused in without a webhook secret:
/// Python's `ValueError`.
const NO_SECRET: &str = "webhook_secret must be provided in SinchConfig for signature verification";

/// Sinch's SMS provider: Python's `SinchSMSProvider`.
#[derive(Clone)]
pub struct SinchSms {
    config: Arc<SinchConfig>,
    batches: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for SinchSms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SinchSms")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl SinchSms {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), a service plan that makes no URL, or a client
    /// that could not be built.
    pub fn new(config: SinchConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: SinchConfig) -> Result<Self, Failure> {
        if let Some(base) = config.api_base_url.as_deref() {
            roomkit_providers_http::validate_api_base_url(base).map_err(Failure::before_request)?;
        }
        let batches = reqwest::Url::parse(&config.api_url())
            .map_err(|_| Failure::unbuilt("its batches endpoint is no URL the client sends to"))?;
        let bearer = format!("Bearer {}", config.api_token);
        let headers = headers_of(&bearer)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::sinch"),
        };
        let client = Client::new(settings)?;
        let keys = [config.api_token.clone()];
        let exit = client.exit(PROVIDER, keys, [bearer.as_str()], &batches);
        Ok(Self {
            config: Arc::new(config),
            batches,
            headers,
            client,
            exit: Arc::new(exit),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.batches], address);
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
        let moved = roomkit_providers_client::replayed_at([&mut self.batches], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }
}

impl SmsProvider for SinchSms {
    fn name(&self) -> &str {
        NAME
    }

    fn from_number(&self) -> &str {
        &self.config.from_number
    }

    /// Sends `event` to `to`: Python's `send(event, to, from_)`. The
    /// sender is `options.from_`, the configuration's when it is `None` or
    /// empty.
    ///
    /// An event with nothing to send (no text, no picture) sends no
    /// request: its result says `empty_message`.
    ///
    /// # Errors
    ///
    /// An answer of success Python cannot read: one that is no JSON, no
    /// JSON object, or whose `id` is neither a text nor `null`.
    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        let sent = self.sent(event, to, options).await;
        sent.map_err(ChannelError::from)
    }

    /// Whether Sinch signed a webhook: Python's `verify_signature(payload,
    /// signature, timestamp=None)`. `payload` is the request's raw body and
    /// `signature` its `X-Sinch-Signature`: the HMAC-SHA1 of the body,
    /// keyed by the webhook secret, in base64, compared as Python's
    /// `hmac.compare_digest` compares texts, in constant time. Any other
    /// writing of it, and a signature beyond ASCII, verifies nothing.
    /// `options.timestamp` is not read, as Python's check reads none
    /// (questioned on RMK-2284: a signed body can be replayed).
    ///
    /// # Errors
    ///
    /// A configuration with no webhook secret, or an empty one: Python's
    /// `ValueError`, in its words.
    fn verify_signature(
        &self,
        payload: &[u8],
        signature: &str,
        options: VerifySignatureOptions,
    ) -> Result<bool, ChannelError> {
        let VerifySignatureOptions { timestamp: _ } = options;
        let secret = self.config.webhook_secret.as_deref().unwrap_or_default();
        if secret.is_empty() {
            return Err(ChannelError::from(RoomKitError::Value(
                NO_SECRET.to_owned(),
            )));
        }
        Ok(signed_by(secret, payload, signature))
    }
}

/// Whether `signature` is the base64 of the HMAC-SHA1 of `payload` keyed by
/// `secret`, as Python compares the two texts: written exactly so, its
/// bytes checked by `ring` in constant time.
fn signed_by(secret: &str, payload: &[u8], signature: &str) -> bool {
    // Python's compare_digest raises on a text beyond ASCII, which its
    // check catches: such a signature verifies nothing.
    if !signature.is_ascii() {
        return false;
    }
    let Ok(tag) = STANDARD.decode(signature) else {
        return false;
    };
    // A signature decoded is the expected one only if written as the
    // expected text is: canonical base64, its padding included.
    if STANDARD.encode(&tag) != signature {
        return false;
    }
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes());
    hmac::verify(&key, payload, &tag).is_ok()
}

/// The JSON body of a batch, its members in the order Python writes them.
#[derive(Serialize)]
struct Batch<'a> {
    from: &'a str,
    to: [&'a str; 1],
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<&'a str>,
    body: Body<'a>,
}

/// A batch's body: its text, or an MMS's pictures and caption.
#[derive(Serialize)]
#[serde(untagged)]
enum Body<'a> {
    Text(&'a str),
    Media(Media<'a>),
}

/// An MMS's body: the first picture's URL, every URL when there are
/// several, and the caption when there is one.
#[derive(Serialize)]
struct Media<'a> {
    url: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    urls: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
}

impl SinchSms {
    /// The result of sending `event` to `to` with `options`, or the error of
    /// an answer of success Python cannot read.
    async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ProviderError> {
        let text = sms_body(&event.content);
        let pictures = media_urls(&event.content);
        let from = options.from_.as_deref().filter(|from| !from.is_empty());
        let from = from.unwrap_or(&self.config.from_number);
        let body = match pictures.first() {
            None if text.is_empty() => return Ok(delivery::final_refusal("empty_message")),
            None => Body::Text(&text),
            Some(first) => Body::Media(Media {
                url: first,
                urls: (pictures.len() > 1).then_some(pictures.as_slice()),
                message: (!text.is_empty()).then_some(text.as_str()),
            }),
        };
        let kind = matches!(body, Body::Media(_)).then_some("mt_media");
        let batch = Batch {
            from,
            to: [to],
            kind,
            body,
        };
        let json = serde_json::to_vec(&batch).unwrap_or_default();
        let call = Call {
            url: &self.batches,
            headers: &self.headers,
            body: Some(&json),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return Ok(delivery::unanswered(&self.exit, &failure)),
        };
        if !(200..300).contains(&answered.status) {
            return Ok(delivery::refused(&self.exit, &answered, Some(sinch_error)));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Sinch's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&answer)
    }
}

/// The headers every request carries: the API token as a bearer, the
/// body's type, and what httpx accepts by default.
fn headers_of(bearer: &str) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    let credentials = HeaderValue::from_str(bearer);
    let mut credentials =
        credentials.map_err(|_| Failure::unbuilt("its API token cannot go in a header"))?;
    credentials.set_sensitive(true);
    headers.insert(AUTHORIZATION, credentials);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// What a refusal of status 400 states, as Python's `parse_sinch_error`
/// reads Sinch's error object: `sinch_<code>`, its code as Python's `str`
/// writes it (`invalid_request` for none), and its `text`, whatever it is
/// (an empty text for none), in the result's data. Nothing for a body that
/// is no JSON object.
fn sinch_error(body: &Value) -> Option<(String, Metadata)> {
    let body = body.as_object()?;
    let code = body
        .get("code")
        .map_or_else(|| "invalid_request".to_owned(), python_str);
    let message = body.get("text").cloned().unwrap_or_else(|| Value::from(""));
    let data = Metadata::from_iter([("message".to_owned(), message)]);
    Some((format!("sinch_{code}"), data))
}

/// The result an answer of success says, as Python reads it: the batch
/// Sinch took, under its `id`.
fn result_of(answer: &Value) -> Result<ProviderResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("Sinch's answer is no JSON object"));
    };
    let id = match answer.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(unread("Sinch's id is no text")),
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
