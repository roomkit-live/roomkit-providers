//! Discord's REST API, as discord.py's `HTTPClient.request` asks it: on
//! the shared client, each request under its rate limits
//! ([`ratelimit`](crate::ratelimit)), tried five times, and its refusals
//! in discord.py's words.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit_providers_client::failure::own;
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Answered, Call, Client, Exit, Failure, Settings, Timeouts, tried_again,
};
use serde_json::Value;
use tokio::time::Instant;

use crate::ratelimit::{Bucket, Limits, Place, Sleep, seconds};

mod error;
#[cfg(test)]
pub(crate) use error::os_words;
pub(crate) use error::{Raised, Refusal, Unanswered};
use error::{sent_again, truthy};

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
mod tests;
