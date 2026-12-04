//! Elastic Email's provider: Python's `ElasticEmailProvider`, on Elastic
//! Email's v2 API (`POST /v2/email/send`, a form), on the shared client.
//!
//! A message is one request, tried once, its key in the form as the v2 API
//! takes it. A message that carries a file sends its form as
//! `multipart/form-data`, the fields as before, then each file under the
//! field Elastic Email's own v2 client names, `filefoobarname`. An answer
//! of success is read as Python reads it: its JSON `success`, true as
//! Python's truth reads it, takes the message under its transaction id;
//! else the message failed, for the error it names. Any other status, and a
//! request that got no answer, is a failed result in Python's words. An
//! answer of success Python cannot read (no JSON, no object, a member of
//! the wrong type) is the error of the send, as Python lets its reader's
//! error out. An answer of success read as JSON records how long its
//! request took (`roomkit.delivery.send_ms`), as Python's does; a refusal,
//! an answer that is no JSON and a request that got no answer record
//! nothing.

use std::sync::Arc;
use std::time::Instant;

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::ChannelError;
use roomkit::providers::email::{EmailProvider, SendOptions};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{self, python_form, record_send_ms};
use roomkit_providers_client::email::{Email, email_of};
use roomkit_providers_client::failure::{own, past_mark};
use roomkit_providers_client::multipart::{self, Part};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde_json::{Map, Value};

use crate::ElasticEmailConfig;

/// The name of the provider's failures.
const PROVIDER: &str = "elasticemail";

/// The name `RoomKit` knows the provider by: Python's class.
const NAME: &str = "ElasticEmailProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The type of the body a request without a file sends.
const FORM: &str = "application/x-www-form-urlencoded";

/// The form field Elastic Email's own v2 client names every file it
/// attaches under (`ApiUtilities.HttpPostFile`), as Python's provider
/// does: the file's name is its part's file name.
const FILE_FIELD: &str = "filefoobarname";

/// Elastic Email's provider: Python's `ElasticEmailProvider`.
#[derive(Clone)]
pub struct ElasticEmail {
    config: Arc<ElasticEmailConfig>,
    email_send: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
}

impl std::fmt::Debug for ElasticEmail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElasticEmail")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl ElasticEmail {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), or a client that could not be built.
    pub fn new(config: ElasticEmailConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: ElasticEmailConfig) -> Result<Self, Failure> {
        let base_url = roomkit_providers_http::validate_api_base_url(&config.base_url)
            .map_err(Failure::before_request)?;
        let email_send = reqwest::Url::parse(base_url)
            .map_err(|_| Failure::unbuilt("its base URL is no URL the client sends to"))?;
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(FORM));
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::elasticemail"),
        };
        let client = Client::new(settings)?;
        let exit = client.exit(PROVIDER, [config.api_key.clone()], [], &email_send);
        Ok(Self {
            config: Arc::new(config),
            email_send,
            headers,
            client,
            exit: Arc::new(exit),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.email_send], address);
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
        let moved = roomkit_providers_client::replayed_at([&mut self.email_send], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }
}

impl EmailProvider for ElasticEmail {
    fn name(&self) -> &str {
        NAME
    }

    /// Sends `event` to `to`: Python's `send(event, to, from_, subject)`.
    /// The sender is `options.from_`, the configuration's when it is `None`
    /// or empty; the subject `options.subject`, empty when `None`.
    ///
    /// The event is one email, every part of a composite in its place, in
    /// order: a media given by a link written in the bodies, a `data:`
    /// URI's bytes attached, a picture among them as any other file. An
    /// event with nothing to send sends no request: its result says
    /// `empty_message`; nor does a media no email can carry (a reference,
    /// a `data:` URI that does not decode, or one whose media type holds a
    /// control character): `invalid_media`. Both are final.
    ///
    /// # Errors
    ///
    /// An answer of success Python cannot read: one that is no JSON, no
    /// JSON object, or whose `data`, transaction id or error is of a type
    /// Python's reader refuses.
    async fn send(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ChannelError> {
        let sent = self.sent(event, to, options).await;
        sent.map_err(ChannelError::from)
    }
}

impl ElasticEmail {
    /// The result of sending `event` to `to` with `options`, or the error of
    /// an answer of success Python cannot read.
    async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ProviderError> {
        let Ok(email) = email_of(&event.content, false) else {
            return Ok(delivery::final_refusal("invalid_media"));
        };
        if email.text.is_empty() && email.html.is_empty() {
            return Ok(delivery::final_refusal("empty_message"));
        }
        let Some((headers, body)) = self.request_of(to, &options, &email) else {
            return Ok(delivery::final_refusal("invalid_media"));
        };
        let call = Call {
            url: &self.email_send,
            headers: &headers,
            body: Some(&body),
            token: None,
        };
        let started = Instant::now();
        let answered = match self.client.answer(call).await {
            Ok(answered) => answered,
            Err(failure) => return Ok(delivery::unanswered(&self.exit, &failure)),
        };
        if !(200..300).contains(&answered.status) {
            return Ok(delivery::refused(&self.exit, &answered, None));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("Elastic Email's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&self.exit, &answer)
    }

    /// The headers and the body of the request `email` sends: its form,
    /// alone as a urlencoded body, or with the email's files as a multipart
    /// one, as httpx writes `data` with `files`. `None` for a file whose
    /// media type no part's header can hold.
    fn request_of(
        &self,
        to: &str,
        options: &SendOptions,
        email: &Email,
    ) -> Option<(HeaderMap, Vec<u8>)> {
        let form = self.form_of(to, options, &email.text, &email.html);
        if email.files.is_empty() {
            return Some((self.headers.clone(), python_form(form).into_bytes()));
        }
        let fields = form
            .into_iter()
            .map(|(name, value)| Part::field(name, value));
        let files = email.files.iter().map(|file| {
            Part::file(
                FILE_FIELD,
                &file.filename,
                &file.mime_type,
                file.data.clone(),
            )
        });
        let parts: Vec<Part> = fields.chain(files).collect();
        let (content_type, body) = multipart::encoded(&parts).ok()?;
        let mut headers = self.headers.clone();
        headers.insert(CONTENT_TYPE, HeaderValue::from_str(&content_type).ok()?);
        Some((headers, body))
    }

    /// The form a message sends, as Python's provider writes its `data`:
    /// the key, the sender (the configuration's when `options` names none or
    /// an empty one), the recipient, the subject, both bodies, whether it is
    /// transactional, and the sender's name when it is no empty text.
    fn form_of<'a>(
        &'a self,
        to: &'a str,
        options: &'a SendOptions,
        text: &'a str,
        html: &'a str,
    ) -> Vec<(&'a str, &'a str)> {
        let from = options.from_.as_deref().filter(|from| !from.is_empty());
        let from = from.unwrap_or(&self.config.from_email);
        let transactional = if self.config.is_transactional {
            "true"
        } else {
            "false"
        };
        let mut pairs = vec![
            ("apikey", self.config.api_key.as_str()),
            ("from", from),
            ("to", to),
            ("subject", options.subject.as_deref().unwrap_or_default()),
            ("bodyText", text),
            ("bodyHtml", html),
            ("isTransactional", transactional),
        ];
        let name = self.config.from_name.as_deref();
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            pairs.push(("fromName", name));
        }
        pairs
    }
}

/// The result an answer of success says, as Python's `_parse_response`
/// reads it: the error it names handed on without a secret `exit` knows,
/// which Python's result would repeat.
fn result_of(exit: &Exit, answer: &Value) -> Result<ProviderResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("Elastic Email's answer is no JSON object"));
    };
    if answer.get("success").is_some_and(truthy) {
        let data = match answer.get("data") {
            None => &Map::new(),
            Some(Value::Object(data)) => data,
            Some(_) => return Err(unread("Elastic Email's data is no JSON object")),
        };
        let id = text_or_none(data.get("transactionid"), "transaction id")?;
        return Ok(ProviderResult {
            provider_message_id: id,
            ..ProviderResult::new(true)
        });
    }
    let error = match answer.get("error") {
        None => Some("unknown_error".to_owned()),
        given => text_or_none(given, "error")?,
    };
    Ok(ProviderResult {
        error: error.map(|error| exit.out_of(&error)),
        ..ProviderResult::new(false)
    })
}

/// A member the result holds as a text, absent or `null` as none; any
/// other type refused, as Python's `ProviderResult` refuses it.
fn text_or_none(value: Option<&Value>, what: &str) -> Result<Option<String>, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(unread(&format!("Elastic Email's {what} is no text"))),
    }
}

/// Whether `value` is true as Python's truth reads a JSON value: `false`,
/// `null`, zero and an empty text, list or object are not.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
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
