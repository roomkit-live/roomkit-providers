//! Telnyx's RCS provider: Python's `TelnyxRCSProvider`, on the Messages API
//! the SMS provider sends through (`POST /v2/messages`, JSON, the API key
//! as a bearer), as an RCS agent, on the shared client.
//!
//! A message is one request, tried once: the agent, the recipient, the type
//! `RCS`, the text when there is one, cut by RFC §6.6's rule to the 3072
//! characters Telnyx takes of it, every picture's URL, the messaging
//! profile when the configuration names one. The endpoint takes no setting
//! that holds a message to RCS, so a send that allows no fallback to SMS
//! sends the same request (RMK-2406). An answer of success is read
//! as Python reads it: `data.id` is the message's, and a `data.type` other
//! than `RCS` says it was carried over SMS. A refusal reads Telnyx's first
//! error as Python's RCS provider reads it, which is not as its SMS
//! provider does; a request that got no answer is a failed result in
//! Python's words. A number's capability is asked at
//! `GET /v2/messaging/rcs/capabilities/<agent>/<number>`.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::providers::rcs::{
    RcsDeliveryResult, RcsProvider, SendOptions, VerifySignatureOptions,
};
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::ProviderError;
use roomkit_core::model::{Metadata, RoomEvent};
use roomkit_providers_client::delivery::{
    self, media_urls, python_str, rcs_result, record_send_ms, sms_body,
};
use roomkit_providers_client::failure::past_mark;
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde::Serialize;
use serde_json::Value;

use crate::provider::{PROVIDER, RETRY, refused, unread};
use crate::signature::verify_telnyx_signature;
use crate::{TelnyxRcsConfig, TelnyxVerifyOptions};

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "TelnyxRCSProvider";

/// The most characters Telnyx takes of an RCS message's text.
const TEXT_LIMIT: usize = 3072;

/// The type of a message Telnyx carries over RCS.
const RCS: &str = "RCS";

/// The words a signature check is refused in without a public key:
/// Python's `ValueError`.
const NO_PUBLIC_KEY: &str =
    "public_key must be provided to TelnyxRCSProvider for signature verification";

/// The keywords of [`TelnyxRcs::new`] beside the configuration: Python's
/// `public_key=None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelnyxRcsOptions {
    /// Telnyx's Ed25519 public key, in base64, which a webhook's signature
    /// is checked with; without one, the check is refused.
    pub public_key: Option<String>,
}

/// Telnyx's RCS provider: Python's `TelnyxRCSProvider`.
#[derive(Clone)]
pub struct TelnyxRcs {
    config: Arc<TelnyxRcsConfig>,
    public_key: Option<String>,
    messages: reqwest::Url,
    base: reqwest::Url,
    headers: HeaderMap,
    asking: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for TelnyxRcs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelnyxRcs")
            .field("config", &self.config)
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

impl TelnyxRcs {
    /// The provider for `config`, checking webhooks with the public key
    /// `options` names.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), or a client that could not be built.
    pub fn new(config: TelnyxRcsConfig, options: TelnyxRcsOptions) -> Result<Self, ProviderError> {
        Self::built(config, options).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: TelnyxRcsConfig, options: TelnyxRcsOptions) -> Result<Self, Failure> {
        roomkit_providers_http::validate_api_base_url(&config.api_base_url)
            .map_err(Failure::before_request)?;
        let unreachable = |_| Failure::unbuilt("its base URL is no URL the client sends to");
        let base = reqwest::Url::parse(&config.api_base_url).map_err(unreachable)?;
        let messages = format!("{}/v2/messages", config.api_base_url.trim_end_matches('/'));
        let messages = reqwest::Url::parse(&messages).map_err(unreachable)?;
        let bearer = format!("Bearer {}", config.api_key);
        let mut headers = asking_of(&bearer)?;
        let asking = headers.clone();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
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
            base,
            headers,
            asking,
            client,
            exit: Arc::new(exit),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let urls = [&mut self.messages, &mut self.base];
        let moved = self.client.pointed_at(urls, address);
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
        let urls = [&mut self.messages, &mut self.base];
        let moved = roomkit_providers_client::replayed_at(urls, fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }

    /// Whether Telnyx signed a webhook, and recently: Python's
    /// `verify_signature(payload, signature, timestamp=None, *,
    /// tolerance_seconds=300)`, the SMS provider's check
    /// ([`TelnyxSms::verify_signature`](crate::TelnyxSms::verify_signature))
    /// by this provider's public key.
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

impl RcsProvider for TelnyxRcs {
    fn name(&self) -> &str {
        NAME
    }

    /// The RCS agent every message is sent as: Python's `sender_id`.
    fn sender_id(&self) -> &str {
        &self.config.agent_id
    }

    /// Sends `event` to `to`: Python's `send(event, to, *, fallback=True)`.
    /// The fallback is not applied: `/v2/messages` takes no setting that
    /// holds a message to RCS (Telnyx's `auto_detect` is the long-SMS
    /// check), so a send without it sends the same request.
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
        _options: SendOptions,
    ) -> Result<RcsDeliveryResult, ChannelError> {
        let sent = self.sent(event, to).await;
        sent.map_err(ChannelError::from)
    }

    /// Whether `phone_number` takes RCS: Python's
    /// `check_capability(phone_number)`, which asks Telnyx of the number
    /// for the agent and reads `data.rcs_enabled` as Python's `bool()`
    /// does. A refusal and a request that got no answer answer `false`.
    ///
    /// # Errors
    ///
    /// An answer of success Python cannot read: one that is no JSON, no
    /// JSON object, or whose `data` is no object.
    async fn check_capability(&self, phone_number: &str) -> Result<bool, ChannelError> {
        let checked = self.checked(phone_number).await;
        checked.map_err(ChannelError::from)
    }

    /// Python's `verify_signature(payload, signature, timestamp)`, with
    /// its default window of 300 seconds
    /// ([`TelnyxRcs::verify_signature`] is told another).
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
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_urls: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    messaging_profile_id: Option<&'a str>,
}

impl TelnyxRcs {
    /// The result of sending `event` to `to`, or the error of an answer of
    /// success Python cannot read.
    async fn sent(&self, event: &RoomEvent, to: &str) -> Result<RcsDeliveryResult, ProviderError> {
        let text = delivery::cut(&sms_body(&event.content), TEXT_LIMIT);
        let pictures = media_urls(&event.content);
        if text.is_empty() && pictures.is_empty() {
            return Ok(rcs_result(delivery::final_refusal("empty_message")));
        }
        let profile = self.config.messaging_profile_id.as_deref();
        let message = Message {
            from: &self.config.agent_id,
            to,
            kind: RCS,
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
            Err(failure) => return Ok(rcs_result(delivery::unanswered(&self.exit, &failure))),
        };
        if !(200..300).contains(&answered.status) {
            let result = delivery::refused(&self.exit, &answered, Some(rcs_error));
            return Ok(rcs_result(result));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Telnyx's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&answer)
    }

    /// Whether Telnyx says `phone_number` takes RCS, or the error of an
    /// answer of success Python cannot read.
    async fn checked(&self, phone_number: &str) -> Result<bool, ProviderError> {
        let base = self.base.as_str().trim_end_matches('/');
        let agent = &self.config.agent_id;
        let written = format!("{base}/v2/messaging/rcs/capabilities/{agent}/{phone_number}");
        let url = reqwest::Url::parse(&written)
            .map_err(|_| unread("the number makes no URL the client sends to"))?;
        let call = Call {
            url: &url,
            headers: &self.asking,
            body: None,
            token: None,
        };
        let Ok(answered) = self.client.answer(call).await else {
            return Ok(false);
        };
        if !(200..300).contains(&answered.status) {
            return Ok(false);
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Telnyx's answer is no JSON: {error}")))?;
        let Value::Object(answer) = answer else {
            return Err(unread("Telnyx's answer is no JSON object"));
        };
        let capabilities = match answer.get("data") {
            None => return Ok(false),
            Some(Value::Object(capabilities)) => capabilities,
            Some(_) => return Err(unread("Telnyx's data is no JSON object")),
        };
        Ok(capabilities.get("rcs_enabled").is_some_and(python_truth))
    }
}

/// The headers a check of a number carries: the API key as a bearer, and
/// what httpx accepts by default.
fn asking_of(bearer: &str) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    let credentials = HeaderValue::from_str(bearer);
    let mut credentials =
        credentials.map_err(|_| Failure::unbuilt("its API key cannot go in a header"))?;
    credentials.set_sensitive(true);
    headers.insert(AUTHORIZATION, credentials);
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// What a refusal of status 400 states, as Python's RCS provider reads it:
/// `errors`, an empty list where the body names none; where Python reads
/// them as false (none, an empty list or object), `telnyx_invalid_request`
/// and an empty message; else the first error's `code`, as Python's `str`
/// writes it (`invalid_request` for none), and its `detail`, whatever it
/// is (an empty text for none), in the result's data. Nothing where
/// Python's reader fails (a body that is no object, errors that are a
/// text, a number or an object, a first error that is no object), which is
/// `invalid_request` with no data.
fn rcs_error(body: &Value) -> Option<(String, Metadata)> {
    let body = body.as_object()?;
    let errors = body
        .get("errors")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    if !python_truth(&errors) {
        let data = Metadata::from_iter([("message".to_owned(), Value::from(""))]);
        return Some(("telnyx_invalid_request".to_owned(), data));
    }
    let first = errors.as_array()?.first()?.as_object()?;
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

/// The result an answer of success says, as Python's `_parse_response`
/// reads it: the message Telnyx took, under its `data.id`, carried over
/// RCS where its `data.type` is `RCS` (or absent), else over SMS, with a
/// fallback.
fn result_of(answer: &Value) -> Result<RcsDeliveryResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("Telnyx's answer is no JSON object"));
    };
    let data = match answer.get("data") {
        None => &serde_json::Map::new(),
        Some(Value::Object(data)) => data,
        Some(_) => return Err(unread("Telnyx's data is no JSON object")),
    };
    let id = match data.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.clone()),
        Some(_) => return Err(unread("Telnyx's id is no text")),
    };
    let over_rcs = data.get("type").is_none_or(|kind| kind == RCS);
    let channel_used = if over_rcs { "rcs" } else { "sms" };
    Ok(RcsDeliveryResult {
        provider_message_id: id,
        channel_used: channel_used.to_owned(),
        fallback: !over_rcs,
        ..RcsDeliveryResult::new(true)
    })
}

/// Whether Python's `if value:` holds: not for `null`, `false`, zero, an
/// empty text, list or object.
fn python_truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(truth) => *truth,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}
