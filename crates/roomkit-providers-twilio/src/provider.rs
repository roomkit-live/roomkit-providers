//! Twilio's SMS provider: Python's `TwilioSMSProvider`, on Twilio's
//! Messages API (`POST /2010-04-01/Accounts/<sid>/Messages.json`, a form,
//! the account's sid and auth token as Basic credentials), on the shared
//! client.
//!
//! A message is one request, tried once: the recipient, the text when
//! there is one, cut to what Twilio takes of it ([`fitted`]), up to ten
//! pictures, and the messaging service when the configuration names one,
//! else the sender. An answer of success is read
//! as Python reads it: the JSON object Twilio answers, whose `sid` is the
//! message's id. Any other status, and a request that got no answer, is a
//! failed result in Python's words, a 400 read as Twilio words its error;
//! an answer of success Python cannot read (no JSON, no object, a `sid`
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
use roomkit::ChannelError;
use roomkit::providers::sms::{SendOptions, SmsProvider, VerifySignatureOptions};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{
    self, media_urls, python_form, python_str, record_send_ms, sms_body,
};
use roomkit_providers_client::failure::{own, past_mark};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde_json::Value;

use crate::TwilioConfig;
use crate::signature::verify_twilio_signature;

/// The name of the provider's failures.
pub(crate) const PROVIDER: &str = "twilio";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "TwilioSMSProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
pub(crate) const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The type of the body every request sends.
const FORM: &str = "application/x-www-form-urlencoded";

/// The most pictures a message sends, as Twilio takes them: the first ten.
pub(crate) const MOST_PICTURES: usize = 10;

/// The most characters Twilio's API takes of a message's body, refusing a
/// longer one (21617); on SMS, the most GSM-7 septets, or UTF-16 code units
/// for a body sent in UCS-2. A carrier may still refuse a long UCS-2 SMS,
/// which Twilio reports later (30019), not as the API's refusal.
pub(crate) const BODY_LIMIT: usize = 1600;

/// The keywords of [`TwilioSms::verify_signature`]: Python's
/// `timestamp=None, url=None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TwilioVerifyOptions {
    /// The request's timestamp header: Twilio signs none, so it is not
    /// read.
    pub timestamp: Option<String>,
    /// The exact URL Twilio called, its scheme, host and query included:
    /// the signature covers it. Behind a proxy, the public URL, not the one
    /// the application sees. Without it, nothing verifies.
    pub url: Option<String>,
}

/// Twilio's SMS provider: Python's `TwilioSMSProvider`.
#[derive(Clone)]
pub struct TwilioSms {
    config: Arc<TwilioConfig>,
    messages: reqwest::Url,
    whatsapp: bool,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for TwilioSms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwilioSms")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl TwilioSms {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), an account that makes no URL, or a client that
    /// could not be built.
    pub fn new(config: TwilioConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    /// Select the `WhatsApp` addressing used by both the typed channel and
    /// the Python binding over the same Messages client.
    #[must_use]
    pub fn with_whatsapp_addresses(mut self) -> Self {
        self.whatsapp = true;
        self
    }

    fn address<'a>(&self, number: &'a str) -> std::borrow::Cow<'a, str> {
        if self.whatsapp && !number.starts_with("whatsapp:") {
            format!("whatsapp:{number}").into()
        } else {
            number.into()
        }
    }

    fn built(config: TwilioConfig) -> Result<Self, Failure> {
        roomkit_providers_http::validate_api_base_url(&config.api_base_url)
            .map_err(Failure::before_request)?;
        let messages = reqwest::Url::parse(&config.api_url())
            .map_err(|_| Failure::unbuilt("its Messages endpoint is no URL the client sends to"))?;
        let credentials = format!("{}:{}", config.account_sid, config.auth_token);
        let basic = format!("Basic {}", STANDARD.encode(credentials));
        let headers = headers_of(&basic)?;
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::twilio"),
        };
        let client = Client::new(settings)?;
        let keys = [config.auth_token.clone()];
        let exit = client.exit(PROVIDER, keys, [basic.as_str()], &messages);
        Ok(Self {
            config: Arc::new(config),
            messages,
            whatsapp: false,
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

    /// Whether Twilio signed a webhook: Python's `verify_signature(payload,
    /// signature, timestamp=None, url=None)`. `payload` is the request's
    /// raw body, `signature` its `X-Twilio-Signature`, and `options.url`
    /// the URL Twilio called; without a URL or a signature, `false`.
    ///
    /// The signed text is the URL, then each parameter of the body read as
    /// a form, sorted by name, written as its name then its value: a name
    /// as the body writes it, a value decoded, a name sent twice by its
    /// last value. Its HMAC-SHA1, keyed by the auth token, in base64, must
    /// be the signature, compared in constant time. A body that is no UTF-8
    /// verifies nothing; a JSON body, which holds no form pair, is covered
    /// by the URL alone, and must be the one the URL's `bodySHA256` names,
    /// which Python's check does not read (HITL 8ab11c41, RMK-2284).
    ///
    /// # Errors
    ///
    /// A signature with a character beyond ASCII, of a body Python reads:
    /// Python's `TypeError` (its `hmac.compare_digest` compares no such
    /// text), where every other bad signature is `false`.
    pub fn verify_signature(
        &self,
        payload: &[u8],
        signature: &str,
        options: TwilioVerifyOptions,
    ) -> Result<bool, ChannelError> {
        // Twilio signs no timestamp: it is not read.
        let TwilioVerifyOptions { timestamp: _, url } = options;
        let token = &self.config.auth_token;
        let verified = verify_twilio_signature(payload, signature, token, url.as_deref());
        verified.map_err(ChannelError::from)
    }
}

impl SmsProvider for TwilioSms {
    fn name(&self) -> &str {
        NAME
    }

    fn from_number(&self) -> &str {
        &self.config.from_number
    }

    /// Sends `event` to `to`: Python's `send(event, to, from_)`. The
    /// sender is `options.from_`, the configuration's when it is `None` or
    /// empty, unless the configuration names a messaging service, which is
    /// sent in its place.
    ///
    /// An event with nothing to send (no text, no picture) sends no
    /// request: its result says `empty_message`.
    ///
    /// # Errors
    ///
    /// An answer of success Python cannot read: one that is no JSON, no
    /// JSON object, or whose `sid` is neither a text nor `null`.
    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        let sent = self.sent(event, to, options).await;
        sent.map_err(ChannelError::from)
    }

    /// Python's `verify_signature(payload, signature, timestamp)`, told no
    /// URL: `false`, as Python's answers without one
    /// ([`TwilioSms::verify_signature`] is told it).
    fn verify_signature(
        &self,
        payload: &[u8],
        signature: &str,
        options: VerifySignatureOptions,
    ) -> Result<bool, ChannelError> {
        let options = TwilioVerifyOptions {
            timestamp: options.timestamp,
            url: None,
        };
        Self::verify_signature(self, payload, signature, options)
    }
}

impl TwilioSms {
    /// The result of sending `event` to `to` with `options`, or the error of
    /// an answer of success Python cannot read.
    async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ProviderError> {
        let pictures = media_urls(&event.content);
        let to = self.address(to);
        let body = fitted(&sms_body(&event.content), &to, !pictures.is_empty());
        if body.is_empty() && pictures.is_empty() {
            return Ok(delivery::final_refusal("empty_message"));
        }
        let from = options.from_.as_deref().filter(|from| !from.is_empty());
        let from = from.unwrap_or(&self.config.from_number);
        let form = self.form_of(&to, &self.address(from), &body, &pictures);
        let call = Call {
            url: &self.messages,
            headers: &self.headers,
            body: Some(form.as_bytes()),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return Ok(delivery::unanswered(&self.exit, &failure)),
        };
        if !(200..300).contains(&answered.status) {
            return Ok(delivery::refused(&self.exit, &answered, Some(twilio_error)));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Twilio's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&answer)
    }

    /// The form a message sends, as Python's provider writes its `data`:
    /// the recipient, the text when it is not empty, the URL of each of the
    /// first ten pictures (`MediaUrl0`...), then the messaging service when
    /// the configuration names one that is not empty, else the sender.
    fn form_of(&self, to: &str, from: &str, body: &str, pictures: &[String]) -> String {
        let names: Vec<String> = (0..pictures.len().min(MOST_PICTURES))
            .map(|at| format!("MediaUrl{at}"))
            .collect();
        let mut pairs = vec![("To", to)];
        if !body.is_empty() {
            pairs.push(("Body", body));
        }
        pairs.extend(
            names
                .iter()
                .map(String::as_str)
                .zip(pictures.iter().map(String::as_str)),
        );
        let service = self.config.messaging_service_sid.as_deref();
        match service.filter(|service| !service.is_empty()) {
            Some(service) => pairs.push(("MessagingServiceSid", service)),
            None => pairs.push(("From", from)),
        }
        python_form(pairs)
    }
}

/// `body` cut by RFC §6.6's rule to what Twilio takes of a message to `to`,
/// an MMS when `mms`, Python's `_fitted`: 1600 characters to a `whatsapp:`
/// address, by which the Messages API tells that channel from SMS, and on
/// an MMS, which Twilio does not segment; on SMS, 1600 GSM-7 septets, or
/// 1600 UTF-16 code units for a text sent in UCS-2, as the API takes it.
fn fitted(body: &str, to: &str, mms: bool) -> String {
    if mms || to.starts_with("whatsapp:") {
        delivery::cut(body, BODY_LIMIT)
    } else {
        delivery::sms_cut(body, BODY_LIMIT, BODY_LIMIT)
    }
}

/// The headers every request carries: the account's Basic credentials,
/// the body's type, and what httpx accepts by default.
pub(crate) fn headers_of(basic: &str) -> Result<HeaderMap, Failure> {
    let mut headers = HeaderMap::new();
    let credentials = HeaderValue::from_str(basic);
    let mut credentials =
        credentials.map_err(|_| Failure::unbuilt("its credentials cannot go in a header"))?;
    credentials.set_sensitive(true);
    headers.insert(AUTHORIZATION, credentials);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(FORM));
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// What a refusal of status 400 states, as Python's `parse_twilio_error`
/// reads Twilio's error object: `twilio_<code>`, its code as Python's
/// `str` writes it (`invalid_request` for none), and its message, whatever
/// it is (an empty text for none), in the result's data. Nothing for a body
/// that is no JSON object.
pub(crate) fn twilio_error(body: &Value) -> Option<(String, Metadata)> {
    let body = body.as_object()?;
    let code = body
        .get("code")
        .map_or_else(|| "invalid_request".to_owned(), python_str);
    let message = body
        .get("message")
        .cloned()
        .unwrap_or_else(|| Value::from(""));
    let data = Metadata::from_iter([("message".to_owned(), message)]);
    Some((format!("twilio_{code}"), data))
}

/// The result an answer of success says, as Python reads it: the message
/// Twilio took, under its `sid`.
pub(crate) fn result_of(answer: &Value) -> Result<ProviderResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("Twilio's answer is no JSON object"));
    };
    let sid = match answer.get("sid") {
        None | Some(Value::Null) => None,
        Some(Value::String(sid)) => Some(sid.clone()),
        Some(_) => return Err(unread("Twilio's sid is no text")),
    };
    Ok(ProviderResult {
        provider_message_id: sid,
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
