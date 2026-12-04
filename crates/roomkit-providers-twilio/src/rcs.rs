//! Twilio's RCS provider: Python's `TwilioRCSProvider`, on the Messages API
//! the SMS provider sends through (`POST
//! /2010-04-01/Accounts/<sid>/Messages.json`, a form, the account's sid and
//! auth token as Basic credentials), through an RCS-enabled messaging
//! service, on the shared client.
//!
//! A message is one request, tried once: the messaging service, the
//! recipient, prefixed `rcs:` where the send allows no fallback to SMS, the
//! text when there is one, cut by RFC §6.6's rule to the 1600 characters
//! Twilio takes of it, and up to ten pictures. Its answers are read as
//! the SMS provider reads them; a result always says the message was
//! carried over RCS, with no fallback, as Python's does: Twilio says which
//! channel carried it only in its status callbacks.

use std::sync::Arc;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::HeaderMap;
use roomkit::ChannelError;
use roomkit::providers::rcs::{
    RcsDeliveryResult, RcsProvider, SendOptions, VerifySignatureOptions,
};
use roomkit_ai::ProviderError;
use roomkit_core::model::RoomEvent;
use roomkit_providers_client::delivery::{
    self, media_urls, python_form, rcs_result, record_send_ms, sms_body,
};
use roomkit_providers_client::failure::past_mark;
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde_json::Value;

use crate::TwilioRcsConfig;
use crate::provider::{
    BODY_LIMIT, MOST_PICTURES, PROVIDER, RETRY, TwilioVerifyOptions, headers_of, refused,
    result_of, twilio_error, unread,
};
use crate::signature::verify_twilio_signature;

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "TwilioRCSProvider";

/// Twilio's RCS provider: Python's `TwilioRCSProvider`.
#[derive(Clone)]
pub struct TwilioRcs {
    config: Arc<TwilioRcsConfig>,
    messages: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for TwilioRcs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwilioRcs")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl TwilioRcs {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), an account that makes no URL, or a client that
    /// could not be built.
    pub fn new(config: TwilioRcsConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: TwilioRcsConfig) -> Result<Self, Failure> {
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
    /// signature, timestamp=None, url=None)`, the SMS provider's check
    /// ([`TwilioSms::verify_signature`](crate::TwilioSms::verify_signature))
    /// keyed by this account's auth token.
    ///
    /// # Errors
    ///
    /// A signature with a character beyond ASCII, of a body Python reads:
    /// Python's `TypeError`, where every other bad signature is `false`.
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

impl RcsProvider for TwilioRcs {
    fn name(&self) -> &str {
        NAME
    }

    /// The messaging service every message is sent through: Python's
    /// `sender_id`.
    fn sender_id(&self) -> &str {
        &self.config.messaging_service_sid
    }

    /// Sends `event` to `to`: Python's `send(event, to, *, fallback=True)`.
    /// Without the fallback, the recipient is written `rcs:<to>`, which
    /// Twilio sends over RCS only.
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
    ) -> Result<RcsDeliveryResult, ChannelError> {
        let sent = self.sent(event, to, options).await;
        sent.map_err(ChannelError::from)
    }

    /// Python's `verify_signature(payload, signature, timestamp)`, told no
    /// URL: `false`, as Python's answers without one
    /// ([`TwilioRcs::verify_signature`] is told it).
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

impl TwilioRcs {
    /// The result of sending `event` to `to` with `options`, or the error of
    /// an answer of success Python cannot read.
    async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<RcsDeliveryResult, ProviderError> {
        let body = delivery::cut(&sms_body(&event.content), BODY_LIMIT);
        let pictures = media_urls(&event.content);
        if body.is_empty() && pictures.is_empty() {
            return Ok(rcs_result(delivery::final_refusal("empty_message")));
        }
        let recipient = if options.fallback {
            to.to_owned()
        } else {
            format!("rcs:{to}")
        };
        let form = self.form_of(&recipient, &body, &pictures);
        let call = Call {
            url: &self.messages,
            headers: &self.headers,
            body: Some(form.as_bytes()),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return Ok(rcs_result(delivery::unanswered(&self.exit, &failure))),
        };
        if !(200..300).contains(&answered.status) {
            let result = delivery::refused(&self.exit, &answered, Some(twilio_error));
            return Ok(rcs_result(result));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Twilio's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&answer).map(rcs_result)
    }

    /// The form a message sends, as Python's provider writes its `data`:
    /// the messaging service, the recipient, the text when it is not empty,
    /// then the URL of each of the first ten pictures (`MediaUrl0`...).
    fn form_of(&self, to: &str, body: &str, pictures: &[String]) -> String {
        let names: Vec<String> = (0..pictures.len().min(MOST_PICTURES))
            .map(|at| format!("MediaUrl{at}"))
            .collect();
        let service = self.config.messaging_service_sid.as_str();
        let mut pairs = vec![("MessagingServiceSid", service), ("To", to)];
        if !body.is_empty() {
            pairs.push(("Body", body));
        }
        pairs.extend(
            names
                .iter()
                .map(String::as_str)
                .zip(pictures.iter().map(String::as_str)),
        );
        python_form(pairs)
    }
}
