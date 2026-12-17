//! Discord's REST API, as discord.py's `HTTPClient.request` asks it: on
//! the shared client, each request under its rate limits
//! ([`ratelimit`](crate::ratelimit)), tried five times, and its refusals
//! in discord.py's words.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use roomkit_providers_client::delivery::python_str;
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Answered, Call, Client, Cut, Exit, Failure, Settings, Timeouts, Transport, tried_again,
};
use serde_json::{Map, Value};
use tokio::time::Instant;

use crate::ratelimit::{Bucket, Limits, Place, Sleep, seconds};

/// The name of the provider's failures.
pub(crate) const PROVIDER: &str = "discord";

/// Where discord.py sends its requests: version 10 of the API.
const BASE: &str = "https://discord.com/api/v10/";

/// How many times discord.py sends a request.
const TRIES: u32 = 5;

/// The statuses discord.py sends again after a wait: a server error but
/// 501 and 503.
const SENT_AGAIN: [u16; 4] = [500, 502, 504, 524];

/// What aiohttp's session bounds every request of discord.py by: the
/// whole request, which the client bounds as a read, and its connection.
const READ_TIMEOUT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// The client tries once: the tries are discord.py's, made here.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// A request to one of Discord's routes.
#[derive(Debug)]
pub(crate) struct Route {
    method: Method,
    /// The path's template, which names the route's rate limits.
    template: &'static str,
    /// The path asked, under the API's.
    path: String,
    /// The channel it is about: the major parameter of its rate limits.
    major: String,
}

impl Route {
    /// `GET /channels/{channel_id}`: a channel.
    pub(crate) fn channel(channel_id: &str) -> Self {
        let path = format!("channels/{channel_id}");
        Self::of(Method::GET, "/channels/{channel_id}", path, channel_id)
    }

    /// `GET /channels/{channel_id}/messages/{message_id}`: a message.
    pub(crate) fn message(channel_id: &str, message_id: &str) -> Self {
        let template = "/channels/{channel_id}/messages/{message_id}";
        let path = format!("channels/{channel_id}/messages/{message_id}");
        Self::of(Method::GET, template, path, channel_id)
    }

    /// `POST /channels/{channel_id}/messages`: a message sent.
    pub(crate) fn send(channel_id: &str) -> Self {
        let path = format!("channels/{channel_id}/messages");
        Self::of(
            Method::POST,
            "/channels/{channel_id}/messages",
            path,
            channel_id,
        )
    }

    /// `PUT …/reactions/{emoji}/@me`: the bot's reaction, `emoji` as
    /// discord.py writes it in the path ([`emoji_in_path`]).
    pub(crate) fn reaction(channel_id: &str, message_id: &str, emoji: &str) -> Self {
        let template = "/channels/{channel_id}/messages/{message_id}/reactions/{emoji}/@me";
        let emoji = emoji_in_path(emoji);
        let path = format!("channels/{channel_id}/messages/{message_id}/reactions/{emoji}/@me");
        Self::of(Method::PUT, template, path, channel_id)
    }

    fn of(method: Method, template: &'static str, path: String, major: &str) -> Self {
        Self {
            method,
            template,
            path,
            major: major.to_owned(),
        }
    }

    /// The route's key among the rate limits: its method and template.
    fn key(&self) -> String {
        format!("{} {}", self.method, self.template)
    }
}

/// An emoji as discord.py writes it in a reaction's path: its `<` and `>`
/// stripped, then `urllib.parse.quote(emoji, safe='')`, which aiohttp's
/// URL then requotes: a letter, a digit, `-._~` and the delimiters
/// `!$&'()*,;=:@` as they are, any other byte of its UTF-8 as `%XX`.
fn emoji_in_path(emoji: &str) -> String {
    let stripped = emoji.trim_matches(['<', '>']);
    let mut written = String::with_capacity(stripped.len());
    for byte in stripped.bytes() {
        let kept = byte.is_ascii_alphanumeric() || b"-._~!$&'()*,;=:@".contains(&byte);
        if kept {
            written.push(char::from(byte));
        } else {
            let _ = write!(written, "%{byte:02X}");
        }
    }
    written
}

/// What a request sends: its body and that body's type, or none.
#[derive(Debug, Default)]
pub(crate) struct Payload {
    pub(crate) content_type: Option<String>,
    pub(crate) body: Option<Vec<u8>>,
}

/// What Discord answered: JSON where it says so, else text (discord.py's
/// `json_or_text`).
#[derive(Debug)]
pub(crate) enum Data {
    Json(Value),
    Text(String),
}

impl Data {
    fn of(answered: &Answered) -> Self {
        let kind = answered.headers.get(CONTENT_TYPE);
        let text = String::from_utf8_lossy(&answered.body).into_owned();
        // A body that says it is JSON and is not is read as text: where
        // discord.py raises the parser's error, the refusal says what came.
        if kind.is_some_and(|kind| kind == "application/json")
            && let Ok(json) = serde_json::from_str(&text)
        {
            return Self::Json(json);
        }
        Self::Text(text)
    }

    /// The member `name` of a JSON object.
    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Self::Json(Value::Object(members)) => members.get(name),
            Self::Json(_) | Self::Text(_) => None,
        }
    }
}

/// What discord.py raises of a request.
#[derive(Debug)]
pub(crate) enum Raised {
    /// Discord refused it: `HTTPException`, and its kinds.
    Refused(Refusal),
    /// It got no answer: what aiohttp raises.
    Unanswered(Unanswered),
    /// Its answer is one discord.py cannot read: a 429 from Discord's edge
    /// that names no `retry_after`, whose `KeyError` leaves `send`.
    Unread(Failure),
}

/// A request that got no answer: the client's failure, and aiohttp's words
/// of it, `str(exc)`, with the name of its class.
#[derive(Debug)]
pub(crate) struct Unanswered {
    /// The client's failure, in its own words: what a reaction raises.
    pub(crate) failure: Failure,
    /// aiohttp's words: `""` for its `TimeoutError`, which has none.
    pub(crate) said: String,
    /// The name of aiohttp's class of it.
    class: &'static str,
}

impl Unanswered {
    /// What aiohttp raises of a request to `url` the client failed as
    /// `failure` says, in its words where the client tells the failure
    /// apart: a request that outlasted the session's timeout, its
    /// `TimeoutError`; a connection that outlasted its own,
    /// `ConnectionTimeoutError`; a connection lost before the head of the
    /// answer, `ServerDisconnectedError`, or reset, `ClientOSError`; a body
    /// cut after the head, `ClientPayloadError`. A connection that could
    /// not be made is aiohttp's `ClientConnectorError`, whose words name
    /// the address it connected to and the system's reason, which the
    /// client does not tell: it is said in the client's words, `own`, as a
    /// request that could not be written is, and a body cut by an error of
    /// the system (a reset), whose words aiohttp joins to the cut's. Those
    /// are differences of words kept, the error's text being diagnostic and
    /// no contract (HITL 1e431160): the requests sent are the same.
    fn of(failure: Failure, url: &reqwest::Url, own: String) -> Self {
        let (said, class) = aiohttp_words(failure.transport_of(), url, own);
        Self {
            failure,
            said,
            class,
        }
    }

    /// What a failed send says of it, Python's `_error_text`: its words, or
    /// the name of its class where it has none.
    pub(crate) fn error(&self) -> &str {
        if self.said.is_empty() {
            self.class
        } else {
            &self.said
        }
    }
}

/// aiohttp's words of a request to `url` that failed as `transport` says,
/// and the name of its class: see [`Unanswered::of`].
fn aiohttp_words(
    transport: Option<Transport>,
    url: &reqwest::Url,
    own: String,
) -> (String, &'static str) {
    let Some(Transport {
        unsent,
        timed_out,
        cut,
        os_error,
        greeting_lost: _,
    }) = transport
    else {
        return (own, "ClientError");
    };
    match (unsent, timed_out) {
        (false, true) => return (String::new(), "TimeoutError"),
        (true, true) => {
            let said = format!("Connection timeout to host {url}");
            return (said, "ConnectionTimeoutError");
        }
        (true, false) => return (own, "ClientConnectorError"),
        (false, false) => {}
    }
    match (cut, os_error) {
        (Some(cut), None) => (payload_words(cut).unwrap_or(own), "ClientPayloadError"),
        // aiohttp joins the system's words to the cut's: a difference of
        // words kept, as for a connection that cannot be made.
        (Some(_), Some(_)) => (own, "ClientPayloadError"),
        (None, Some(code)) => (os_words(code), "ClientOSError"),
        (None, None) => ("Server disconnected".to_owned(), "ServerDisconnectedError"),
    }
}

/// aiohttp's words of a body cut as `cut` says, its connection closed with
/// no error: the `ClientPayloadError` of its parser's `ContentLengthError`
/// or `TransferEncodingError`. `None` for a body its head did not frame,
/// which a closed connection ends whole.
fn payload_words(cut: Cut) -> Option<String> {
    let parsed = match cut {
        Cut::Length { received, expected } => format!(
            "<ContentLengthError: 400, message='Not enough data to satisfy content length header \
             (received {received} of {expected} bytes).'>"
        ),
        Cut::Chunked => "<TransferEncodingError: 400, message='Not enough data to satisfy \
                         transfer length header.'>"
            .to_owned(),
        Cut::Unframed => return None,
    };
    Some(format!("Response payload is not completed: {parsed}"))
}

/// Python's words of the system's error `code`, `str()` of its `OSError`,
/// which aiohttp's `ClientOSError` is: `[Errno 104] Connection reset by
/// peer`. The system's text is the one Rust's I/O error writes before the
/// number it adds.
pub(crate) fn os_words(code: i32) -> String {
    let written = std::io::Error::from_raw_os_error(code).to_string();
    let added = format!(" (os error {code})");
    let text = written.strip_suffix(&added).unwrap_or(&written);
    format!("[Errno {code}] {text}")
}

/// Whether aiohttp sends a request that failed as `failure` says once
/// more, where its method is idempotent: a connection lost, or reset, once
/// the request was sent and before the head of its answer came. Not a
/// connection that could not be made, nor a request that timed out, nor
/// an answer whose body was cut, which aiohttp reads past its tries.
fn sent_again(failure: &Failure) -> bool {
    failure.transport_of().is_some_and(|transport| {
        !transport.unsent && !transport.timed_out && transport.cut.is_none()
    })
}

/// A refusal: its status, and discord.py's words of it, `str(exc)`.
#[derive(Debug)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) said: String,
}

impl Refusal {
    /// discord.py's `NotFound` or `Forbidden`.
    pub(crate) fn is_not_found_or_forbidden(&self) -> bool {
        matches!(self.status, 403 | 404)
    }

    /// `HTTPException`'s words of an answer of `status` and `data`:
    /// `{status} {reason} (error code: {code}): {text}`.
    fn of(status: u16, data: &Data) -> Self {
        let reason = StatusCode::from_u16(status).ok();
        let reason = reason
            .and_then(|status| status.canonical_reason())
            .unwrap_or("");
        let (code, text) = match data {
            Data::Json(Value::Object(members)) => {
                let code = members
                    .get("code")
                    .map_or_else(|| "0".to_owned(), python_str);
                (code, text_of(members))
            }
            Data::Json(other) if truthy(other) => ("0".to_owned(), python_str(other)),
            Data::Json(_) => ("0".to_owned(), String::new()),
            Data::Text(text) => ("0".to_owned(), text.clone()),
        };
        let mut said = format!("{status} {reason} (error code: {code})");
        if !text.is_empty() {
            said.push_str(": ");
            said.push_str(&text);
        }
        Self { status, said }
    }
}

/// The text of an error object: its `message`, and a line for each error
/// its `errors` hold (`In {path}: {messages}`).
fn text_of(members: &Map<String, Value>) -> String {
    let base = members.get("message").map(python_str).unwrap_or_default();
    let Some(Value::Object(errors)) = members.get("errors").filter(|errors| truthy(errors)) else {
        return base;
    };
    let mut flat = Vec::new();
    flattened(errors, "", &mut flat);
    let lines: Vec<String> = flat
        .into_iter()
        .map(|(path, said)| format!("In {path}: {said}"))
        .collect();
    format!("{base}\n{}", lines.join("\n"))
}

/// discord.py's `_flatten_error_dict`: each error under its dotted path,
/// the messages of an `_errors` list joined by a space.
fn flattened(errors: &Map<String, Value>, under: &str, flat: &mut Vec<(String, String)>) {
    for (name, value) in errors {
        let path = if under.is_empty() {
            name.clone()
        } else {
            format!("{under}.{name}")
        };
        let Value::Object(members) = value else {
            flat.push((path, python_str(value)));
            continue;
        };
        match members.get("_errors") {
            Some(Value::Array(listed)) => {
                let said: Vec<String> = listed
                    .iter()
                    .map(|error| error.get("message").map(python_str).unwrap_or_default())
                    .collect();
                flat.push((path, said.join(" ")));
            }
            _ => flattened(members, &path, flat),
        }
    }
}

/// Python's truth of a JSON value.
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

/// Discord's REST API with the bot's token.
#[derive(Clone)]
pub(crate) struct Rest {
    pub(crate) client: Client,
    pub(crate) exit: Arc<Exit>,
    base: reqwest::Url,
    headers: HeaderMap,
    limits: Arc<Limits>,
}

impl std::fmt::Debug for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rest").finish_non_exhaustive()
    }
}

impl Rest {
    /// The API with the bot's `token`.
    pub(crate) fn new(token: &str) -> Result<Self, Failure> {
        Self::reading_for(token, READ_TIMEOUT)
    }

    /// The API with the bot's `token`, each request answered within `read`
    /// (discord.py's session total, 300 seconds).
    pub(crate) fn reading_for(token: &str, read: Duration) -> Result<Self, Failure> {
        let base = reqwest::Url::parse(BASE).map_err(|_| Failure::unbuilt("its endpoint"))?;
        let settings = Settings {
            timeouts: Timeouts::new(read, CONNECT_TIMEOUT)?,
            max_retries: 0,
            retry: RETRY,
            refused,
            tried_again: tried_again!("roomkit::providers::discord"),
        };
        let client = Client::new(settings)?;
        let authorization = format!("Bot {token}");
        let mut written = HeaderValue::from_str(&authorization)
            .map_err(|_| Failure::unbuilt("its token is no header value"))?;
        written.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, written);
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        let exit = client.exit(
            PROVIDER,
            [token.to_owned()],
            [authorization.as_str()],
            &base,
        );
        Ok(Self {
            client,
            exit: Arc::new(exit),
            base,
            headers,
            limits: Arc::new(Limits::new()),
        })
    }

    /// Sends the requests to `address` instead, over plain HTTP: a test's
    /// fake of the server.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, address: std::net::SocketAddr) {
        let moved = self.client.pointed_at([&mut self.base], address);
        assert!(moved, "the endpoint is pointed at the fake");
    }

    /// The API as a replay drives it: its requests sent to `fake`, a
    /// loopback address, over plain HTTP, its clock at `clock`, its waits
    /// kept, which it gives back.
    #[cfg(feature = "replay")]
    pub(crate) fn replaying(
        mut self,
        fake: std::net::SocketAddr,
        clock: f64,
    ) -> Result<(Self, roomkit_providers_client::ReplayWaits), Failure> {
        roomkit_providers_client::replayed_at([&mut self.base], fake)?;
        let waits = self.client.replaying(clock);
        Ok((self, waits))
    }

    /// What Discord answered `route` with `payload`, as discord.py's
    /// `request` reads it: under the global limit and the route's bucket,
    /// a 429 waited out where Discord's edge sent it, a passing server
    /// error sent again, five times at most.
    pub(crate) async fn request(&self, route: &Route, payload: &Payload) -> Result<Data, Raised> {
        let url = self
            .base
            .join(&route.path)
            .map_err(|_| self.unwritten(&self.base, "its path"))?;
        let mut headers = self.headers.clone();
        if let Some(kind) = &payload.content_type {
            let kind =
                HeaderValue::from_str(kind).map_err(|_| self.unwritten(&url, "its body's type"))?;
            headers.insert(CONTENT_TYPE, kind);
        }
        self.limits.global_over().await;
        let taken = self
            .limits
            .bucket(&route.key(), &route.major, Instant::now());
        self.take_place(&taken.bucket).await;
        let lease = Lease {
            rest: self,
            bucket: Some(&taken.bucket),
        };
        let tried = self.tries(route, &url, &headers, payload, &taken).await;
        if let Some(sleep) = lease.released() {
            self.wait(sleep.wait).await;
            sleep.refilled();
        }
        tried
    }

    /// Waits for a place in `bucket`: for a place freed, or for the time
    /// the bucket names, then for its refill (discord.py's `acquire`).
    async fn take_place(&self, bucket: &Arc<Bucket>) {
        while let Place::Wait(wait, freed) = bucket.acquire(Instant::now()) {
            tokio::select! {
                () = self.wait(wait) => {
                    let sleep = bucket.refreshing().await;
                    self.wait(sleep.wait).await;
                    sleep.refilled();
                }
                () = freed => {}
            }
        }
    }

    /// The tries of a request with its place in `taken`'s bucket.
    async fn tries(
        &self,
        route: &Route,
        url: &reqwest::Url,
        headers: &HeaderMap,
        payload: &Payload,
        taken: &crate::ratelimit::Taken,
    ) -> Result<Data, Raised> {
        let mut tries = 0;
        loop {
            let call = Call {
                url,
                headers,
                body: payload.body.as_deref(),
                token: None,
            };
            let answered = self.answered(&route.method, call).await;
            let answered = answered.map_err(|failure| self.unanswered(failure, url))?;
            let data = Data::of(&answered);
            self.read_limits(route, taken, &answered);
            let status = answered.status;
            if (200..300).contains(&status) {
                return Ok(data);
            }
            if status == 429 {
                let via = answered
                    .headers
                    .get("via")
                    .is_some_and(|via| !via.is_empty());
                if !via || matches!(data, Data::Text(_)) {
                    return Err(Raised::Refused(Refusal::of(status, &data)));
                }
                let Some(retry_after) = data.get("retry_after").and_then(Value::as_f64) else {
                    let unread = Failure::unreadable("the retry_after of a rate limit");
                    return Err(Raised::Unread(unread));
                };
                let global = data.get("global").is_some_and(truthy);
                let hold = global.then(|| self.limits.hold_all());
                self.wait(seconds(retry_after)).await;
                drop(hold);
            } else if SENT_AGAIN.contains(&status) {
                self.wait(Duration::from_secs(u64::from(1 + tries * 2)))
                    .await;
            } else {
                return Err(Raised::Refused(Refusal::of(status, &data)));
            }
            tries += 1;
            if tries == TRIES {
                return Err(Raised::Refused(Refusal::of(status, &data)));
            }
        }
    }

    /// What the client answered `call`, as aiohttp's session asks it: a
    /// request of an idempotent method (aiohttp's `IDEMPOTENT_METHODS`)
    /// whose connection was lost or reset before the head of its answer
    /// came is sent once more, at once, before discord.py reads the
    /// failure ([`sent_again`]).
    async fn answered(&self, method: &Method, call: Call<'_>) -> Result<Answered, Failure> {
        let idempotent = [
            Method::GET,
            Method::HEAD,
            Method::OPTIONS,
            Method::TRACE,
            Method::PUT,
            Method::DELETE,
        ]
        .contains(method);
        match self.client.answer_as(method, call).await {
            Err(failure) if idempotent && sent_again(&failure) => {
                self.client.answer_as(method, call).await
            }
            answered => answered,
        }
    }

    /// What aiohttp raises of a request to `url` the client failed as
    /// `failure` says.
    fn unanswered(&self, failure: Failure, url: &reqwest::Url) -> Raised {
        let own = self.exit.leave(&failure).message;
        Raised::Unanswered(Unanswered::of(failure, url, own))
    }

    /// The failure of a request to `url` that could not be written.
    fn unwritten(&self, url: &reqwest::Url, what: &'static str) -> Raised {
        let said = format!("the request could not be written: {what}");
        self.unanswered(Failure::said(vec![own(said)], false, None), url)
    }

    /// Reads the rate limits an answer names: the bucket Discord names,
    /// and, but on a 429, how many requests it has left.
    fn read_limits(&self, route: &Route, taken: &crate::ratelimit::Taken, answered: &Answered) {
        let named = answered.headers.get("x-ratelimit-bucket");
        if let Some(named) = named.and_then(|named| named.to_str().ok()) {
            self.limits.named(taken, &route.key(), &route.major, named);
        }
        if answered.headers.contains_key("x-ratelimit-remaining") && answered.status != 429 {
            let (now, wall) = (Instant::now(), self.client.now());
            taken.bucket.update(&answered.headers, now, wall);
        }
    }

    /// Waits `wait` through the client: a wait of nothing is none.
    async fn wait(&self, wait: Duration) {
        if !wait.is_zero() {
            self.client.wait(wait).await;
        }
    }
}

/// A request's place in its bucket, released when the request ends, or
/// where it is dropped before: discord.py's `__aexit__`, which runs either
/// way.
struct Lease<'a> {
    rest: &'a Rest,
    bucket: Option<&'a Arc<Bucket>>,
}

impl Lease<'_> {
    /// The request ended: the wait before its bucket fills again, where it
    /// left the bucket empty.
    fn released(mut self) -> Option<Sleep> {
        self.bucket.take().and_then(Bucket::release)
    }
}

impl Drop for Lease<'_> {
    /// A request dropped before it ended releases its place, and where it
    /// leaves the bucket empty fills it again once its reset is waited: at
    /// once for a reset of nothing, else in a task of its own.
    fn drop(&mut self) {
        let Some(sleep) = self.bucket.take().and_then(Bucket::release) else {
            return;
        };
        if sleep.wait.is_zero() {
            return sleep.refilled();
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let client = self.rest.client.clone();
        runtime.spawn(async move {
            client.wait(sleep.wait).await;
            sleep.refilled();
        });
    }
}

/// The failure of an answer the client reads as a refusal: never used,
/// since the provider reads every answer itself ([`Client::answer_as`]).
fn refused(status: u16, _body: &[u8]) -> Failure {
    Failure::said(vec![own(format!("http_{status}"))], false, Some(status))
}

#[cfg(test)]
mod limits_tests;

#[cfg(test)]
mod tests {
    use reqwest::Method;
    use reqwest::header::HeaderMap;
    use roomkit_providers_client::harness::fake::{Door, Fake, Reply};
    use roomkit_providers_client::{Call, Cut, Transport};
    use serde_json::json;

    use super::{Data, Refusal, Rest, aiohttp_words, emoji_in_path, sent_again};

    // What aiohttp raises of a request that got no answer, by what the
    // client tells of it: a session's timeout, a connection's
    // (`Connection timeout to host {url}`, aiohttp's client), a connection
    // lost; one that could not be made, and a body cut by a reset, in the
    // client's words.
    #[test]
    fn a_request_that_got_no_answer_is_worded_as_aiohttp_words_it() {
        let url = reqwest::Url::parse("https://discord.com/api/v10/channels/1/messages").unwrap();
        let transport = |unsent, timed_out| {
            Some(Transport {
                unsent,
                timed_out,
                cut: None,
                os_error: None,
                greeting_lost: false,
            })
        };
        let after_head = |cut, os_error| {
            Some(Transport {
                unsent: false,
                timed_out: false,
                cut,
                os_error,
                greeting_lost: false,
            })
        };
        let code = crate::testing::reset_code();
        let reset = Some(code);
        let reset_message = format!("[Errno {code}] Connection reset by peer");
        let own = "the connection to the provider failed";
        let length = Cut::Length {
            received: 10,
            expected: 20,
        };
        let worded = [
            (
                after_head(None, reset),
                reset_message.as_str(),
                "ClientOSError",
            ),
            (
                after_head(Some(Cut::Chunked), None),
                "Response payload is not completed: <TransferEncodingError: 400, \
                 message='Not enough data to satisfy transfer length header.'>",
                "ClientPayloadError",
            ),
            (
                after_head(Some(length), None),
                "Response payload is not completed: <ContentLengthError: 400, \
                 message='Not enough data to satisfy content length header (received 10 of \
                 20 bytes).'>",
                "ClientPayloadError",
            ),
            (
                after_head(Some(Cut::Unframed), None),
                own,
                "ClientPayloadError",
            ),
            (
                after_head(Some(Cut::Chunked), reset),
                own,
                "ClientPayloadError",
            ),
            (transport(false, true), "", "TimeoutError"),
            (
                transport(true, true),
                "Connection timeout to host https://discord.com/api/v10/channels/1/messages",
                "ConnectionTimeoutError",
            ),
            (
                transport(false, false),
                "Server disconnected",
                "ServerDisconnectedError",
            ),
            (transport(true, false), own, "ClientConnectorError"),
        ];
        for (transport, said, class) in worded {
            let words = aiohttp_words(transport, &url, own.to_owned());
            assert_eq!(words, (said.to_owned(), class), "{transport:?}");
        }
    }

    // aiohttp sends an idempotent request once more where its connection
    // was lost once the request left, and not where the connection could
    // not be made: a lookup the system refuses is tried once
    // (the_channel_read_refused, whose replay sees no request either way),
    // one whose connection is lost twice (the_channel_read_lost).
    #[tokio::test]
    async fn a_lookup_whose_connection_is_refused_is_not_sent_again() {
        let rest = Rest::new("token").unwrap();
        let door = Door::open().await;
        let lost = Fake::behind(&door, vec![Reply::Refused]);
        let headers = HeaderMap::new();
        let mut again = Vec::new();
        for address in [door.refusing(), lost.address] {
            let url = format!("http://{address}/api/v10/channels/1");
            let url = reqwest::Url::parse(&url).unwrap();
            let call = Call {
                url: &url,
                headers: &headers,
                body: None,
                token: None,
            };
            let failed = rest.client.answer_as(&Method::GET, call).await;
            again.push(sent_again(&failed.unwrap_err()));
        }
        assert_eq!(again, [false, true]);
    }

    // What discord.py and aiohttp write of each in a reaction's path.
    #[test]
    fn an_emoji_is_quoted_as_discord_py_quotes_it() {
        let quoted = [
            ("\u{1f44d}", "%F0%9F%91%8D"),
            ("<:party:7>", ":party:7"),
            ("a/b+c d", "a%2Fb%2Bc%20d"),
            ("!$&'()*,;=@", "!$&'()*,;=@"),
            ("100%", "100%25"),
        ];
        for (emoji, path) in quoted {
            assert_eq!(emoji_in_path(emoji), path, "{emoji}");
        }
    }

    // `str(HTTPException(...))` of each answer.
    #[test]
    fn a_refusal_is_worded_as_discord_py_words_it() {
        let nested = json!({"code": 50035, "message": "Invalid Form Body", "errors": {
            "embeds": {"0": {"description": {"_errors": [
                {"code": "A", "message": "Too long."}, {"code": "B", "message": "Bad."}
            ]}}},
            "flags": "odd",
        }});
        let worded = [
            (
                400,
                Data::Json(nested),
                "400 Bad Request (error code: 50035): Invalid Form Body\n\
                In embeds.0.description: Too long. Bad.\nIn flags: odd",
            ),
            (
                404,
                Data::Json(json!({"message": "Unknown Channel", "code": 10003})),
                "404 Not Found (error code: 10003): Unknown Channel",
            ),
            (
                503,
                Data::Text("upstream connect error".to_owned()),
                "503 Service Unavailable (error code: 0): upstream connect error",
            ),
            (
                500,
                Data::Text(String::new()),
                "500 Internal Server Error (error code: 0)",
            ),
            (
                400,
                Data::Json(json!({})),
                "400 Bad Request (error code: 0)",
            ),
        ];
        for (status, data, said) in worded {
            assert_eq!(Refusal::of(status, &data).said, said);
        }
    }
}
