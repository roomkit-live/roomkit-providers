//! VoiceMeUp's SMS provider: Python's `VoiceMeUpSMSProvider`, on
//! VoiceMeUp's `queue_sms` API (`POST /api/v1.1/json/queue_sms`, a form
//! carrying the user and the auth token), on the shared client.
//!
//! A message with a picture is one request: the first picture's URL, and
//! the text as its caption. A text is one request, or, longer than a part
//! (1000 characters), the parts it is cut into at a line break or a white
//! space, which join back to it ([`split`]), sent one after the other: the
//! first that fails ends the send, and the last result is the send's. The
//! numbers are sent without their leading `+`. Each part is tried once. An
//! answer of success is read as Python reads it: VoiceMeUp's JSON, whose
//! `response_details` say whether the message was queued, and under which
//! hash, or why not. Any other status, and a request that got no answer, is
//! a failed result in Python's words; an answer of success Python cannot
//! read (no JSON, details or messages that are no objects, a hash or a code
//! that is no text) is the error of the send, as Python lets its reader's
//! error out. Each answer of success read as JSON records how long its
//! request took (`roomkit.delivery.send_ms`), as Python's does.

use std::sync::Arc;
use std::time::Instant;

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit::providers::sms::{SendOptions, SmsProvider};
use roomkit::{ChannelError, RoomKitError};
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::{ChannelId, InboundMessage, Metadata, ProviderResult, RoomEvent};
use roomkit_providers_client::delivery::{self, media_urls, python_form, record_send_ms, sms_body};
use roomkit_providers_client::failure::{own, past_mark};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{Call, Client, Exit, Failure, Settings, Timeouts, tried_again};
use serde_json::{Map, Value};

use crate::VoiceMeUpConfig;
use crate::mms::{ConfigureMmsOptions, Mms, TimedOut, Untimed};
use crate::wrap::split;

/// The name of the provider's failures.
const PROVIDER: &str = "voicemeup";

/// The name `RoomKit` knows the provider by: Python's class.
pub(crate) const NAME: &str = "VoiceMeUpSMSProvider";

/// No answer is waited for again: the provider makes one try, as Python's.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The type of the body every request sends.
const FORM: &str = "application/x-www-form-urlencoded";

/// The longest part a message sends, in characters: Python's
/// `_MAX_SEGMENT_LENGTH`.
const PART: usize = 1000;

/// VoiceMeUp's SMS provider: Python's `VoiceMeUpSMSProvider`. Its clones
/// share the parts of a split MMS it keeps ([`parse_inbound`](Self::parse_inbound)).
#[derive(Clone)]
pub struct VoiceMeUpSms {
    pub(crate) config: Arc<VoiceMeUpConfig>,
    queue: reqwest::Url,
    headers: HeaderMap,
    pub(crate) client: Client,
    exit: Arc<Exit>,
    mms: Arc<Mms>,
}

impl std::fmt::Debug for VoiceMeUpSms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceMeUpSms")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl VoiceMeUpSms {
    /// The provider for `config`.
    ///
    /// # Errors
    ///
    /// A failure before any request: a base URL Python's validator refuses
    /// (over plain HTTP to another machine, with user information, with no
    /// scheme or no host), or a client that could not be built.
    pub fn new(config: VoiceMeUpConfig) -> Result<Self, ProviderError> {
        Self::built(config).map_err(|failure| Exit::unbuilt(PROVIDER, &failure))
    }

    fn built(config: VoiceMeUpConfig) -> Result<Self, Failure> {
        if let Some(base) = config.api_base_url.as_deref() {
            roomkit_providers_http::validate_api_base_url(base).map_err(Failure::before_request)?;
        }
        let queue =
            reqwest::Url::parse(&format!("{}queue_sms", config.base_url())).map_err(|_| {
                Failure::unbuilt("its queue_sms endpoint is no URL the client sends to")
            })?;
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(FORM));
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        let settings = Settings {
            timeouts: Timeouts::new(config.timeout, config.connect_timeout)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::voicemeup"),
        };
        let client = Client::new(settings)?;
        let exit = client.exit(PROVIDER, [config.auth_token.clone()], [], &queue);
        Ok(Self {
            config: Arc::new(config),
            queue,
            headers,
            client,
            exit: Arc::new(exit),
            mms: Arc::new(Mms::new()),
        })
    }

    /// How the provider joins the two webhooks of a split MMS: Python's
    /// `configure_mms(*, timeout_seconds=5.0, on_timeout=None)`. It holds
    /// for the parts to come and for the first parts still waiting.
    pub fn configure_mms(&self, options: ConfigureMmsOptions) {
        self.mms.configure(options);
    }

    /// The message a VoiceMeUp webhook brings, received on `channel_id`:
    /// Python's `parse_inbound(payload, channel_id)`. `payload` is the
    /// webhook's JSON object.
    ///
    /// The first part of a split MMS (an attachment whose URL ends with
    /// `.mms.html`, or of type `text/html` whose URL holds `.mms.`) is kept
    /// and gives `None`; the next webhook of its sender, recipient and time
    /// of transmission gives the message of its picture with the first
    /// part's text, and both hashes joined by a `+` as its id. A first
    /// part whose picture does not come within the configured time
    /// ([`configure_mms`](Self::configure_mms)) is handed, as a text alone,
    /// to its callback. Its timer runs on the Tokio runtime this is called
    /// on; called outside any, the part waits for its picture for ever, as
    /// Python's does with no event loop running. Any other webhook gives
    /// its message: from `source_number`, its content `message` and the
    /// picture, its external id, its idempotency key and its provider's id
    /// `sms_hash`, its raw payload the whole webhook, its metadata
    /// `destination_number`, `direction`, `datetime_transmission` and
    /// `has_attachment`.
    ///
    /// VoiceMeUp signs no webhook: check where it comes from otherwise.
    ///
    /// # Errors
    ///
    /// [`RoomKitError::Value`] for a field that holds no text where the
    /// message holds one (`source_number`, `message`, `sms_hash`, a
    /// picture's URL or type); a `message` Python reads as false (`null`,
    /// `0`) is no text beside a picture, which it leaves uncaptioned.
    pub fn parse_inbound(
        &self,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Option<InboundMessage>, RoomKitError> {
        self.mms.parse(payload, channel_id)
    }

    /// For a binding whose host times the first parts itself (Python's
    /// event loop), never for a host of this crate:
    /// [`parse_inbound`](Self::parse_inbound) that starts no timer, and
    /// gives the key a first part is kept under instead
    /// ([`take_timed_out`](Self::take_timed_out)).
    ///
    /// # Errors
    ///
    /// As [`parse_inbound`](Self::parse_inbound)'s.
    #[doc(hidden)]
    pub fn parse_inbound_untimed(
        &self,
        payload: &Metadata,
        channel_id: &ChannelId,
    ) -> Result<Untimed, RoomKitError> {
        self.mms.parse_untimed(payload, channel_id)
    }

    /// For a binding whose host times the first parts itself: the first
    /// part kept under `key`, taken out once its time has passed, as the
    /// message of its text alone, its picture's fields left out, with its
    /// sender; `None` once it is no longer kept. What is done with it, the
    /// callback or the warning, is the host's.
    #[doc(hidden)]
    pub fn take_timed_out(&self, key: &str) -> Option<TimedOut> {
        self.mms.take_timed_out(key)
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the endpoint.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.queue], address);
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
        let moved = roomkit_providers_client::replayed_at([&mut self.queue], fake);
        moved.map_err(|failure| self.exit.leave(&failure))?;
        Ok(self)
    }
}

impl SmsProvider for VoiceMeUpSms {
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
    /// A text longer than a part that cuts into none (white space alone),
    /// as Python's raises; an answer of success Python cannot read.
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

impl VoiceMeUpSms {
    /// The result of sending `event` to `to` with `options`, or the error of
    /// a send Python fails.
    async fn sent(
        &self,
        event: &RoomEvent,
        to: &str,
        options: SendOptions,
    ) -> Result<ProviderResult, ProviderError> {
        let text = sms_body(&event.content);
        let pictures = media_urls(&event.content);
        if text.is_empty() && pictures.is_empty() {
            return Ok(delivery::final_refusal("empty_message"));
        }
        let from = options.from_.as_deref().filter(|from| !from.is_empty());
        let from = from
            .unwrap_or(&self.config.from_number)
            .trim_start_matches('+');
        let to = to.trim_start_matches('+');
        if let Some(picture) = pictures.first() {
            // An MMS is one message, its text with its first attachment.
            let result = self.part(&text, to, from, Some(picture)).await?;
            return Ok(if result.success {
                delivery::fully_sent(&[result])
            } else {
                result
            });
        }
        let (leading, last) = parts_of(&text);
        let mut sent = Vec::new();
        for part in leading.iter().chain([&last]) {
            let result = self.part(part, to, from, None).await?;
            if !result.success {
                // A retry would send the parts before it again.
                return Ok(delivery::partly_sent(result, &sent));
            }
            sent.push(result);
        }
        Ok(delivery::fully_sent(&sent))
    }

    /// The result of one request: `message` sent to `to` from `from`, with
    /// `attachment` when there is one.
    async fn part(
        &self,
        message: &str,
        to: &str,
        from: &str,
        attachment: Option<&str>,
    ) -> Result<ProviderResult, ProviderError> {
        let mut pairs = vec![
            ("username", self.config.username.as_str()),
            ("auth_token", self.config.auth_token.as_str()),
            ("source_number", from),
            ("destination_number", to),
        ];
        if !message.is_empty() {
            pairs.push(("message", message));
        }
        if let Some(attachment) = attachment.filter(|attachment| !attachment.is_empty()) {
            pairs.push(("attachment", attachment));
        }
        let form = python_form(pairs);
        let call = Call {
            url: &self.queue,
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
            return Ok(delivery::refused(&self.exit, &answered, None));
        }
        let answer: Value = serde_json::from_slice(past_mark(&answered.body))
            .map_err(|error| unread(&format!("VoiceMeUp's answer is no JSON: {error}")))?;
        record_send_ms(NAME, started);
        result_of(&answer, &self.exit)
    }
}

/// The parts `text` is sent in, those before the last and the last,
/// Python's `_split_message`: the text as it is when it fits in a part,
/// else the parts [`split`] cuts it into.
fn parts_of(text: &str) -> (Vec<String>, String) {
    split(text, PART)
}

/// The result an answer of success says, as Python's `_parse_response`
/// reads it: for a status of `error`, the first message's code
/// (`unknown_error` for none, none for `null`) and its text (`_content`, the code for none)
/// as the result's description, without a secret `exit` knows; else the
/// message queued, under the `_content` of the first message whose code is
/// `queued_sms_hash`, none where no message is. A message alone is read as
/// a list of one.
fn result_of(answer: &Value, exit: &Exit) -> Result<ProviderResult, ProviderError> {
    let Value::Object(answer) = answer else {
        return Err(unread("VoiceMeUp's answer is no JSON object"));
    };
    let details = object_or_empty(answer.get("response_details"), "response_details")?;
    let messages = messages_of(&details)?;
    if details.get("response_status").and_then(Value::as_str) == Some("error") {
        let first = messages
            .first()
            .map(|message| object_of(message, "message"))
            .transpose()?;
        let code = match first.and_then(|first| first.get("code")) {
            None => Some("unknown_error".to_owned()),
            Some(Value::Null) => None,
            Some(Value::String(code)) => Some(code.clone()),
            Some(_) => return Err(unread("VoiceMeUp's error code is no text")),
        };
        let description = match first.and_then(|first| first.get("_content")) {
            None => code.clone().map_or(Value::Null, Value::from),
            Some(Value::String(said)) => Value::from(exit.out_of(said)),
            Some(other) => other.clone(),
        };
        return Ok(ProviderResult {
            error: code.map(|code| exit.out_of(&code)),
            metadata: Metadata::from_iter([("description".to_owned(), description)]),
            ..ProviderResult::new(false)
        });
    }
    let mut hash = None;
    for message in &messages {
        let message = object_of(message, "message")?;
        if message.get("code").and_then(Value::as_str) == Some("queued_sms_hash") {
            hash = match message.get("_content") {
                None | Some(Value::Null) => None,
                Some(Value::String(hash)) => Some(hash.clone()),
                Some(_) => return Err(unread("VoiceMeUp's hash is no text")),
            };
            break;
        }
    }
    Ok(ProviderResult {
        provider_message_id: hash,
        ..ProviderResult::new(true)
    })
}

/// The messages `details` holds under `response_messages.message`, as
/// Python reads them: a list as it is, an object as a list of one, none
/// where Python reads the value as false.
fn messages_of(details: &Map<String, Value>) -> Result<Vec<Value>, ProviderError> {
    let holder = object_or_empty(details.get("response_messages"), "response_messages")?;
    match holder.get("message") {
        None => Ok(Vec::new()),
        Some(Value::Array(messages)) => Ok(messages.clone()),
        Some(message @ Value::Object(_)) => Ok(vec![message.clone()]),
        Some(value) if !truthy(value) => Ok(Vec::new()),
        Some(_) => Err(unread("VoiceMeUp's messages are no list")),
    }
}

/// The object `value` is, an empty one where there is none; `what` names
/// it in the error of any other value.
fn object_or_empty<'a>(
    value: Option<&'a Value>,
    what: &str,
) -> Result<std::borrow::Cow<'a, Map<String, Value>>, ProviderError> {
    match value {
        None => Ok(std::borrow::Cow::Owned(Map::new())),
        Some(Value::Object(members)) => Ok(std::borrow::Cow::Borrowed(members)),
        Some(_) => Err(unread(&format!("VoiceMeUp's {what} is no JSON object"))),
    }
}

/// The object `value` is; `what` names it in the error of any other value.
fn object_of<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, ProviderError> {
    value
        .as_object()
        .ok_or_else(|| unread(&format!("a {what} of VoiceMeUp's is no JSON object")))
}

/// Whether `value` is true as Python's truth reads a JSON value: `false`,
/// `null`, zero and an empty text, list or object are not.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

/// The error of an answer of success the provider cannot read, or of a
/// send Python fails: final.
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A text that fits in a part is sent as it is, its new lines kept;
    /// one character more and it is cut after its line break, kept, as
    /// Python's is.
    #[test]
    fn a_text_of_a_part_is_sent_as_written() {
        let fits = format!("{}\n{}", "a".repeat(500), "b".repeat(499));
        assert_eq!(parts_of(&fits), (vec![], fits));
        let over = format!("{}\n{}", "a".repeat(500), "b".repeat(500));
        let cut = (vec![format!("{}\n", "a".repeat(500))], "b".repeat(500));
        assert_eq!(parts_of(&over), cut);
    }

    /// An error whose code is `null` names no error, as Python's result
    /// does, its description the message's text, or none.
    #[test]
    fn an_error_of_no_code_names_none() {
        let config = VoiceMeUpConfig::new("desk", "placeholder-not-a-key", "+15145551234");
        let provider = VoiceMeUpSms::new(config).unwrap();
        let error_of = |message: Value| {
            let answer = json!({"response_details": {
                "response_status": "error",
                "response_messages": {"message": message},
            }});
            let result = result_of(&answer, &provider.exit).unwrap();
            (result.success, result.error, result.metadata)
        };
        let (success, error, metadata) = error_of(json!({"code": null, "_content": "Bad number"}));
        assert_eq!((success, error), (false, None));
        assert_eq!(metadata["description"], json!("Bad number"));
        let (_, error, metadata) = error_of(json!({"code": null}));
        assert_eq!((error, &metadata["description"]), (None, &Value::Null));
    }
}
