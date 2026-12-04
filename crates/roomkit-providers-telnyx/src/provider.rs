//! Telnyx's SMS provider: Python's `TelnyxSMSProvider`, on Telnyx's
//! Messages API (`POST /v2/messages`, JSON, the API key as a bearer), on
//! the shared client.
//!
//! A message is one request, tried once: the sender, the recipient, the
//! text when there is one, an SMS's cut by RFC §6.6's rule to what Telnyx
//! takes of it (1530 GSM-7 septets, or 670 UTF-16 code units for a text
//! sent in UCS-2) and an MMS's as the channel cut it, every picture's URL,
//! and the messaging profile when the configuration names one. An answer
//! of success is read as Python reads it: the JSON object Telnyx answers,
//! whose `data.id` is the message's. Any other status, and a request that
//! got no answer, is a failed result in Python's words, a 400 read as
//! Telnyx words its first error; an answer of success Python cannot read
//! (no JSON, no object, a `data` that is no object, an `id` that is no
//! text) is the error of the send, as Python lets its reader's error out.
//! An answer of success read as JSON records how long its request took
//! (`roomkit.delivery.send_ms`), as Python's does; a refusal, an answer
//! that is no JSON and a request that got no answer record nothing.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::providers::sms::{SendOptions, SmsProvider, VerifySignatureOptions};
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{self, media_urls, python_str, record_send_ms, sms_body};
use roomkit_providers_client::failure::{own, past_mark};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde::Serialize;
use serde_json::Value;

use crate::TelnyxConfig;
use crate::signature::verify_telnyx_signature;

/// The name of the provider's failures.
pub(crate) const PROVIDER: &str = "telnyx";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "TelnyxSMSProvider";

/// The most GSM-7 septets Telnyx takes of an SMS text.
const GSM7_LIMIT: usize = 1530;

/// The most UTF-16 code units Telnyx takes of an SMS text sent in UCS-2.
const UCS2_LIMIT: usize = 670;

/// No answer is waited for again: the provider makes one try, as Python's.
pub(crate) const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The window a signature's timestamp must fall in, in seconds either side
/// of the clock: Python's `tolerance_seconds=300`.
const WINDOW: u64 = 300;

/// The words a signature check is refused in without a public key:
/// Python's `ValueError`.
const NO_PUBLIC_KEY: &str =
    "public_key must be provided to TelnyxSMSProvider for signature verification";

/// The keywords of [`TelnyxSms::new`] beside the configuration: Python's
/// `public_key=None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelnyxSmsOptions {
    /// Telnyx's Ed25519 public key, in base64, which a webhook's signature
    /// is checked with; without one, the check is refused.
    pub public_key: Option<String>,
}

/// The keywords of [`TelnyxSms::verify_signature`]: Python's
/// `timestamp=None, *, tolerance_seconds=300`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TelnyxVerifyOptions {
    /// The request's `Telnyx-Timestamp`, in seconds since 1970: the
    /// signature covers it, and it must fall in the window.
    pub timestamp: Option<String>,
    /// How far from the clock the timestamp may be, in seconds, either
    /// side: 300 by default.
    pub tolerance_seconds: u64,
}

impl Default for TelnyxVerifyOptions {
    fn default() -> Self {
        Self {
            timestamp: None,
            tolerance_seconds: WINDOW,
        }
    }
}

/// Telnyx's SMS provider: Python's `TelnyxSMSProvider`.
#[derive(Clone)]
pub struct TelnyxSms {
    config: Arc<TelnyxConfig>,
    public_key: Option<String>,
    messages: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for TelnyxSms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelnyxSms")
            .field("config", &self.config)
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

impl TelnyxSms {
    /// The provider for `config`, checking webhooks with the public key
    /// `options` names.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), or a client that could not be built.
    pub fn new(config: TelnyxConfig, options: TelnyxSmsOptions) -> Result<Self, ProviderError> {
        Self::built(config, options).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: TelnyxConfig, options: TelnyxSmsOptions) -> Result<Self, Failure> {
        roomkit_providers_http::validate_api_base_url(&config.api_base_url)
            .map_err(Failure::before_request)?;
        let messages = reqwest::Url::parse(&config.api_url())
            .map_err(|_| Failure::unbuilt("its Messages endpoint is no URL the client sends to"))?;
        let bearer = format!("Bearer {}", config.api_key);
        let headers = headers_of(&bearer)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::telnyx"),
        };
        let client = Client::new(settings)?;
        let keys = [config.api_key.clone()];
        let exit = client.exit(PROVIDER, keys, [bearer.as_str()], &messages);
        Ok(Self {
            config: Arc::new(config),
            public_key: options.public_key,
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

    /// Whether Telnyx signed a webhook, and recently: Python's
    /// `verify_signature(payload, signature, timestamp=None, *,
    /// tolerance_seconds=300)`. `payload` is the request's raw body,
    /// `signature` its `Telnyx-Signature-Ed25519` and `options.timestamp`
    /// its `Telnyx-Timestamp`; the timestamp must be within
    /// `options.tolerance_seconds` of the clock, and the signature the
    /// Ed25519 signature of the timestamp, a `|` and the body by the
    /// public key. Anything else is `false`.
    ///
    /// # Errors
    ///
    /// A provider built with no public key, or an empty one: Python's
    /// `ValueError`, in its words.
    pub fn verify_signature(
        &self,
        payload: &[u8],
        signature: &str,
        options: TelnyxVerifyOptions,
    ) -> Result<bool, ChannelError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64());
        self.verify_signature_at(payload, signature, options, now)
    }

    /// [`verify_signature`](Self::verify_signature) with the clock at
    /// `now`, in seconds since 1970: for a replay of recorded cases, whose
    /// clock is stopped.
    #[doc(hidden)]
    pub fn verify_signature_at(
        &self,
        payload: &[u8],
        signature: &str,
        options: TelnyxVerifyOptions,
        now: f64,
    ) -> Result<bool, ChannelError> {
        let public_key = self.public_key.as_deref().unwrap_or_default();
        if public_key.is_empty() {
            return Err(ChannelError::from(RoomKitError::Value(
                NO_PUBLIC_KEY.to_owned(),
            )));
        }
        let TelnyxVerifyOptions {
            timestamp,
            tolerance_seconds,
        } = options;
        Ok(verify_telnyx_signature(
            payload,
            signature,
            timestamp.as_deref(),
            public_key,
            tolerance_seconds,
            now,
        ))
    }
}

impl SmsProvider for TelnyxSms {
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
    /// JSON object, whose `data` is no object, or whose `id` is neither a
    /// text nor `null`.
    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        let sent = self.sent(event, to, options).await;
        sent.map_err(ChannelError::from)
    }

    /// Python's `verify_signature(payload, signature, timestamp)`, with
    /// its default window of 300 seconds
    /// ([`TelnyxSms::verify_signature`] is told another).
    fn verify_signature(
        &self,
        payload: &[u8],
        signature: &str,
        options: VerifySignatureOptions,
    ) -> Result<bool, ChannelError> {
        let options = TelnyxVerifyOptions {
            timestamp: options.timestamp,
            ..TelnyxVerifyOptions::default()
        };
        Self::verify_signature(self, payload, signature, options)
    }
}

/// The JSON body of a message, its members in the order Python writes
/// them.
#[derive(Serialize)]
struct Message<'a> {
    from: &'a str,
    to: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_urls: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    messaging_profile_id: Option<&'a str>,
}

impl TelnyxSms {
    /// The result of sending `event` to `to` with `options`, or the error of
    /// an answer of success Python cannot read.
    async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ProviderError> {
        let pictures = media_urls(&event.content);
        let text = sms_body(&event.content);
        // An MMS's text, which Telnyx documents no limit for, goes as the
        // channel cut it.
        let text = if pictures.is_empty() {
            delivery::sms_cut(&text, GSM7_LIMIT, UCS2_LIMIT)
        } else {
            text
        };
        if text.is_empty() && pictures.is_empty() {
            return Ok(delivery::final_refusal("empty_message"));
        }
        let from = options.from_.as_deref().filter(|from| !from.is_empty());
        let from = from.unwrap_or(&self.config.from_number);
        let profile = self.config.messaging_profile_id.as_deref();
        let message = Message {
            from,
            to,
            text: (!text.is_empty()).then_some(text.as_str()),
            media_urls: (!pictures.is_empty()).then_some(pictures.as_slice()),
            messaging_profile_id: profile.filter(|profile| !profile.is_empty()),
        };
        let json = serde_json::to_vec(&message).unwrap_or_default();
        let call = Call {
            url: &self.messages,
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
            return Ok(delivery::refused(&self.exit, &answered, Some(telnyx_error)));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Telnyx's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&answer)
    }
}

/// The headers every request carries: the API key as a bearer, the body's
/// type, and what httpx accepts by default.
fn headers_of(bearer: &str) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    let credentials = HeaderValue::from_str(bearer);
    let mut credentials =
        credentials.map_err(|_| Failure::unbuilt("its API key cannot go in a header"))?;
    credentials.set_sensitive(true);
    headers.insert(AUTHORIZATION, credentials);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// What a refusal of status 400 states, as Python's `parse_telnyx_error`
/// reads Telnyx's error object: for a first error, `telnyx_<code>`, its
/// code as Python's `str` writes it (`invalid_request` for none), and its
/// `detail`, whatever it is (an empty text for none), in the result's data;
/// for no error, `invalid_request` and no data. Nothing for a body Python's
/// reader fails on (no JSON object, errors that are no list of objects).
fn telnyx_error(body: &Value) -> Option<(String, Metadata)> {
    let body = body.as_object()?;
    let errors = body.get("errors");
    let first = match errors {
        None | Some(Value::Null | Value::Bool(false)) => None,
        Some(Value::Array(errors)) => errors.first(),
        Some(Value::String(text)) if text.is_empty() => None,
        Some(Value::Object(members)) if members.is_empty() => None,
        Some(Value::Number(number)) if number.as_f64() == Some(0.0) => None,
        Some(_) => return None,
    };
    let Some(first) = first else {
        return Some(("invalid_request".to_owned(), Metadata::new()));
    };
    let first = first.as_object()?;
    let code = first
        .get("code")
        .map_or_else(|| "invalid_request".to_owned(), python_str);
    let message = first
        .get("detail")
        .cloned()
        .unwrap_or_else(|| Value::from(""));
    let data = Metadata::from_iter([("message".to_owned(), message)]);
    Some((format!("telnyx_{code}"), data))
}

/// The result an answer of success says, as Python reads it: the message
/// Telnyx took, under its `data.id`.
fn result_of(answer: &Value) -> Result<ProviderResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("Telnyx's answer is no JSON object"));
    };
    let data = match answer.get("data") {
        None => return Ok(ProviderResult::new(true)),
        Some(Value::Object(data)) => data,
        Some(_) => return Err(unread("Telnyx's data is no JSON object")),
    };
    let id = match data.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(unread("Telnyx's id is no text")),
    };
    Ok(ProviderResult {
        provider_message_id: id,
        ..ProviderResult::new(true)
    })
}

/// The error of an answer of success the provider cannot read: final.
pub(crate) fn unread(message: &str) -> ProviderError {
    let options = ProviderErrorOptions {
        provider: PROVIDER.to_owned(),
        ..ProviderErrorOptions::default()
    };
    ProviderError::new(message.to_owned(), options)
}

/// The failure of an answer the client reads as a refusal: never used,
/// since the provider reads every answer itself ([`Client::answer`]).
pub(crate) fn refused(status: u16, _body: &[u8]) -> Failure {
    Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
}
