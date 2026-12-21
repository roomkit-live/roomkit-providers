//! One request and its tries: what Python's client does of a request that
//! fails, up to the configuration's `max_retries`.
//!
//! A whole answer is read inside its try, so an answer lost while it is
//! read is tried again. A streamed answer is tried until its head came:
//! what happens to it afterwards is the reader's.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};

use crate::HttpTransportError;
use crate::client::Client;
use crate::credential::TokenSource;
use crate::endpoint::{has_user_information, shown_url};
use crate::failure::{Cut, Failure, Secrets};

/// The most bytes of an answer read whole: a server that sends more fails
/// the request.
pub const ANSWER_LIMIT: usize = 4 * 1024 * 1024;

/// What a request with a body says its body is, unless a header of the
/// provider's says otherwise.
const JSON: &str = "application/json";

/// What every request names the client with, in its `User-Agent`, unless a
/// header of the provider's does: `roomkit-providers/` and the version of
/// the workspace.
pub const USER_AGENT: &str = concat!("roomkit-providers/", env!("CARGO_PKG_VERSION"));

/// A wait a client takes between two tries.
pub type Wait = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The clock a `retry-after` date is read against, and the wait between
/// two tries: the system's, which a test replaces (`Client::set_pace`,
/// under the `harness` feature).
#[derive(Clone)]
pub struct Pace {
    /// The seconds since 1970.
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
    /// Waits before the next try.
    pub wait: Arc<dyn Fn(Duration) -> Wait + Send + Sync>,
}

impl Default for Pace {
    fn default() -> Self {
        let now = || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            since.map_or(0.0, |since| since.as_secs_f64())
        };
        Self {
            now: Arc::new(now),
            wait: Arc::new(|wait| Box::pin(tokio::time::sleep(wait))),
        }
    }
}

impl fmt::Debug for Pace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pace").finish_non_exhaustive()
    }
}

/// What is asked of an endpoint: one request, as each of its tries sends
/// it.
#[derive(Clone, Copy)]
pub struct Call<'a> {
    /// Where the request is sent. Its user information, when it holds
    /// some, is sent as Basic credentials.
    pub url: &'a reqwest::Url,
    /// The headers the request carries. Every request also names the
    /// client that sends it ([`USER_AGENT`]), and one with a body says that
    /// its body is JSON, unless a header here already does. An
    /// `Authorization` here is not sent where the URL holds user
    /// information: the Basic credentials are the request's, as with
    /// Python's client.
    pub headers: &'a HeaderMap,
    /// The body of a `POST`, a JSON document; `None` for a `GET`. A call
    /// sent with another method ([`Client::answer_as`]) carries its body,
    /// when it has one, the same way.
    pub body: Option<&'a [u8]>,
    /// The host's source of the bearer token the request carries, asked
    /// before each of its tries: the token is the try's `Authorization`,
    /// in place of one among `headers`, and nothing the answer says shows
    /// it. `None` for a request that carries what its headers say.
    pub token: Option<&'a dyn TokenSource>,
}

impl fmt::Debug for Call<'_> {
    /// Where the request goes, by its origin, the names of its headers and
    /// how many bytes its body is: never the user information, the path or
    /// the query of its URL, the value of a header or the body, each of
    /// which may hold a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<&str> = self.headers.keys().map(HeaderName::as_str).collect();
        f.debug_struct("Call")
            .field("url", &shown_url(self.url.as_str()))
            .field("headers", &headers)
            .field("body_bytes", &self.body.map(<[u8]>::len))
            .field("token", &self.token.is_some())
            .finish()
    }
}

/// A header of a provider's configuration, as a request carries it: its
/// name, and its value, which no `Debug` form shows, since a host may put a
/// credential in a header of any name. `None` for a name or a value that
/// is no HTTP header's.
#[must_use]
pub fn configured_header(name: &str, value: &str) -> Option<(HeaderName, HeaderValue)> {
    let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
    let mut value = HeaderValue::from_str(value).ok()?;
    value.set_sensitive(true);
    Some((name, value))
}

/// What an answer is shown without: the token its try was sent with, which
/// a server may send back. It is removed from what the client hands on of
/// the answer, in what a JSON document decodes to, so that no failure built
/// from it, whoever builds it, holds the token. An answer that does not hold
/// it is handed on as it came.
#[derive(Clone, Default)]
pub(crate) struct Hidden(Option<Secrets>);

impl Hidden {
    fn of(token: Option<&str>) -> Self {
        Self(token.map(|token| Secrets::of([token.to_owned()])))
    }

    /// `text` without the token.
    pub(crate) fn text(&self, text: String) -> String {
        match &self.0 {
            Some(token) => token.out_of_answer(&text),
            None => text,
        }
    }

    /// `body` without the token.
    pub(crate) fn bytes(&self, body: Vec<u8>) -> Vec<u8> {
        let Some(token) = &self.0 else {
            return body;
        };
        // What is no UTF-8 is searched as a failure would quote it.
        let text = String::from_utf8_lossy(&body);
        let cleaned = token.out_of_answer(&text);
        if cleaned == text {
            body
        } else {
            cleaned.into_bytes()
        }
    }
}

/// The head of an answer, and what the answer is shown without.
pub(crate) struct Opened {
    pub(crate) response: reqwest::Response,
    pub(crate) hidden: Hidden,
}

/// The `Authorization` of a try whose call names a source of tokens: the
/// token is the try's own, in place of one among the call's headers.
enum Bearer {
    /// The token, as a bearer.
    Token(HeaderValue),
    /// The source gave an empty token: the try carries no `Authorization`,
    /// and never the one among the call's headers in its place.
    Absent,
}

/// The `Authorization` of a try that carries `token`.
fn bearer(token: &str) -> Result<Bearer, Failed> {
    if token.is_empty() {
        return Ok(Bearer::Absent);
    }
    let invalid = |fault: &str| {
        let said =
            format!("the token source gave a token that is not a valid HTTP header value: {fault}");
        Failed::Final(Failure::before_request(said))
    };
    // HeaderValue accepts tabs and non-ASCII bytes, and the Bearer prefix
    // hides a leading space. Check the token before attaching that prefix.
    if token.trim() != token {
        return Err(invalid("it starts or ends with whitespace"));
    }
    if token.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(invalid("it holds a control character"));
    }
    if !token.is_ascii() {
        return Err(invalid("it holds a character outside visible ASCII"));
    }
    let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| invalid("it cannot be encoded"))?;
    bearer.set_sensitive(true);
    Ok(Bearer::Token(bearer))
}

/// An answer read whole, whatever its status: what a provider that reads
/// each status itself is given ([`Client::answer`]).
#[derive(Debug)]
pub struct Answered {
    /// The answer's status.
    pub status: u16,
    /// The answer's headers.
    pub headers: HeaderMap,
    /// The answer's body, within the bound the client reads up to.
    pub body: Vec<u8>,
}

/// Whether a try hands on an answer whose status is no success.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Statuses {
    /// Only an answer of success: any other ends the request as the
    /// provider reads a refusal, a redirect as none followed.
    Successful,
    /// Every answer, for the provider to read.
    Every,
}

/// How a try ended without an answer.
enum Failed {
    /// The request failed for good.
    Final(Failure),
    /// Another try comes after this wait.
    Again(Duration),
}

/// Why an answer's body was not read.
enum Unread {
    /// It is past [`ANSWER_LIMIT`].
    TooLong,
    /// The connection failed while it was read, once the bytes it holds
    /// came.
    Lost(reqwest::Error, u64),
}

impl Client {
    /// Sends `call` until a whole answer comes or no try is left: the
    /// answer's body, within [`ANSWER_LIMIT`], and whether the server said
    /// it is JSON.
    ///
    /// # Errors
    ///
    /// The failure that ended the request: one that could not be built, a
    /// connection lost or an answer that did not come in time once no try
    /// is left, a redirect, a status the provider reads as a refusal, or an
    /// answer past [`ANSWER_LIMIT`].
    pub async fn send(&self, call: Call<'_>) -> Result<(Vec<u8>, bool), Failure> {
        let (body, json, _) = self.send_headed(call).await?;
        Ok((body, json))
    }

    /// As [`send`](Self::send), with the headers of the answer: what a
    /// provider reads of it beside its body, the vendor's id of the request
    /// (`x-request-id`).
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn send_headed(&self, call: Call<'_>) -> Result<(Vec<u8>, bool, HeaderMap), Failure> {
        let answered = self.until_whole(call, None, Statuses::Successful).await?;
        let Answered { headers, body, .. } = answered;
        Ok((body, is_json(&headers), headers))
    }

    /// Sends `call` until a whole answer comes or no try is left, and hands
    /// it on whatever its status, a redirect included, which is not
    /// followed: for a provider that reads every status itself, as
    /// Python's delivery providers read what `raise_for_status` raises. A
    /// status the retry rule names is still tried again while a try is
    /// left.
    ///
    /// # Errors
    ///
    /// The failure that ended the request with no answer: one that could
    /// not be built, a connection lost or an answer that did not come in
    /// time once no try is left, or an answer past what the client reads.
    pub async fn answer(&self, call: Call<'_>) -> Result<Answered, Failure> {
        self.until_whole(call, None, Statuses::Every).await
    }

    /// As [`answer`](Self::answer), each try sent with `method` rather
    /// than the one the call's body names (`POST` for a body, `GET` for
    /// none): for an endpoint asked otherwise, as a `PUT` whose body is
    /// empty.
    ///
    /// # Errors
    ///
    /// As [`answer`](Self::answer).
    pub async fn answer_as(
        &self,
        method: &reqwest::Method,
        call: Call<'_>,
    ) -> Result<Answered, Failure> {
        self.until_whole(call, Some(method), Statuses::Every).await
    }

    /// Waits `wait` as the client waits between two tries, by its pace: for
    /// a provider that tries again by rules of its own, through
    /// [`answer`](Self::answer), whose waits a replay keeps as it keeps the
    /// client's.
    pub async fn wait(&self, wait: Duration) {
        (self.pace.wait)(wait).await;
    }

    /// Sends `call`, with `method` where one is named, until a whole answer
    /// of `statuses` comes or no try is left.
    async fn until_whole(
        &self,
        call: Call<'_>,
        method: Option<&reqwest::Method>,
        statuses: Statuses,
    ) -> Result<Answered, Failure> {
        let mut retries_taken = 0;
        loop {
            match self.whole(call, method, retries_taken, statuses).await {
                Ok(answered) => return Ok(answered),
                Err(failed) => self.again(failed, &mut retries_taken).await?,
            }
        }
    }

    /// Sends `call` until the head of an answer comes or no try is left:
    /// the answer, its body still to read.
    pub(crate) async fn open(&self, call: Call<'_>) -> Result<Opened, Failure> {
        let mut retries_taken = 0;
        loop {
            match self
                .head(call, None, retries_taken, false, Statuses::Successful)
                .await
            {
                Ok(opened) => return Ok(opened),
                Err(failed) => self.again(failed, &mut retries_taken).await?,
            }
        }
    }

    /// Waits before another try, or gives the failure that ends the request.
    async fn again(&self, failed: Failed, retries_taken: &mut u32) -> Result<(), Failure> {
        match failed {
            Failed::Final(error) => Err(error),
            Failed::Again(wait) => {
                (self.tried_again)(*retries_taken, wait);
                (self.pace.wait)(wait).await;
                *retries_taken = retries_taken.saturating_add(1);
                Ok(())
            }
        }
    }

    /// Whether a try is left after `retries_taken`.
    fn left(&self, retries_taken: u32) -> bool {
        retries_taken < self.max_retries
    }

    /// The failure of a try that lost its connection, `failure`: another
    /// try when one is left.
    fn lost(&self, failure: Failure, retries_taken: u32) -> Failed {
        if self.left(retries_taken) {
            let now = (self.pace.now)();
            let wait = match self.unanswered_only {
                Some(backoff) => backoff.delay(retries_taken),
                None => self.retry.delay(retries_taken, None, now),
            };
            Failed::Again(wait)
        } else {
            Failed::Final(failure)
        }
    }

    /// The request of one try of `call`, sent with `method` where one is
    /// named, with what the client writes of its own beside the call's
    /// headers, and `bearer`, the token of the host's source for this try,
    /// as its `Authorization`.
    fn request(
        &self,
        call: Call<'_>,
        method: Option<&reqwest::Method>,
        bearer: Option<Bearer>,
    ) -> reqwest::RequestBuilder {
        let mut headers = call.headers.clone();
        match bearer {
            Some(Bearer::Token(bearer)) => drop(headers.insert(AUTHORIZATION, bearer)),
            Some(Bearer::Absent) => drop(headers.remove(AUTHORIZATION)),
            None => {}
        }
        // A header of the provider's replaces the client's own. The name is
        // written on the request, not given to the HTTP client, which would
        // also send it to a proxy that opens a tunnel.
        let agent = headers.entry(reqwest::header::USER_AGENT);
        agent.or_insert(HeaderValue::from_static(USER_AGENT));
        // The user information of a URL goes as Basic credentials, which
        // the HTTP client writes: they are the request's `Authorization`,
        // in place of one among the call's headers, as with Python's
        // client.
        if has_user_information(call.url) {
            headers.remove(AUTHORIZATION);
        }
        let method = match (method, call.body) {
            (Some(method), _) => method.clone(),
            (None, Some(_)) => reqwest::Method::POST,
            (None, None) => reqwest::Method::GET,
        };
        let request = self.http.request(method, call.url.clone());
        let request = match call.body {
            Some(body) => {
                let kind = headers.entry(CONTENT_TYPE);
                kind.or_insert(HeaderValue::from_static(JSON));
                request.body(body.to_vec())
            }
            None => request,
        };
        request.headers(headers)
    }

    /// One try, its answer read whole.
    async fn whole(
        &self,
        call: Call<'_>,
        method: Option<&reqwest::Method>,
        retries_taken: u32,
        statuses: Statuses,
    ) -> Result<Answered, Failed> {
        let opened = self.head(call, method, retries_taken, true, statuses);
        let Opened { response, hidden } = opened.await?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        match read_body(response, self.answer_limit).await {
            Ok(body) => Ok(Answered {
                status,
                headers,
                body: hidden.bytes(body),
            }),
            Err(Unread::Lost(error, received)) => {
                let cut = Failure::body_cut(&error, Cut::of(&headers, received));
                Err(self.lost(cut, retries_taken))
            }
            // A refusal past what a request reads keeps its status, as
            // `head` keeps it for a refusal it reads itself.
            Err(Unread::TooLong) if !(200..300).contains(&status) => Ok(Answered {
                status,
                headers,
                body: Vec::new(),
            }),
            Err(Unread::TooLong) => {
                let limit = self.answer_limit;
                let said = format!("the provider's answer is longer than {limit} bytes");
                Err(Failed::Final(Failure::unreadable(said)))
            }
        }
    }

    /// One try up to the head of its answer: the answer when its status is
    /// a success, or any answer `statuses` hands on, the failure that ends
    /// the request, or the wait before another try. The body of a refusal
    /// is read here; one lost while it is read is tried again only for an
    /// answer asked `whole`, as Python's client reads a refused stream
    /// outside its tries.
    async fn head(
        &self,
        call: Call<'_>,
        method: Option<&reqwest::Method>,
        retries_taken: u32,
        whole: bool,
        statuses: Statuses,
    ) -> Result<Opened, Failed> {
        let now = (self.pace.now)();
        // The host's source is asked before each try: a token it could not
        // give ends the request, with no try left to take.
        let token = match call.token {
            Some(source) => {
                let asked = source.token().await;
                Some(asked.map_err(|error| Failed::Final(Failure::credential(error)))?)
            }
            None => None,
        };
        let hidden = Hidden::of(token.as_deref());
        let bearer = token.as_deref().map(bearer).transpose()?;
        let request = self.request(call, method, bearer);
        let response = match self.dispatch(request).await {
            Ok(response) => response,
            // A request that could not be built never left: it fails the
            // same however many times it is tried, so it is final.
            Err(reason @ (HttpTransportError::NotSent | HttpTransportError::Unavailable)) => {
                let failure =
                    Failure::host_transport(matches!(reason, HttpTransportError::NotSent));
                return Err(self.lost(failure, retries_taken));
            }
            Err(HttpTransportError::TimedOut { unsent }) => {
                return Err(self.lost(Failure::host_timeout(unsent), retries_taken));
            }
            Err(HttpTransportError::Refused) => {
                return Err(Failed::Final(Failure::before_request(
                    "HTTP transport refused the request",
                )));
            }
            Err(HttpTransportError::Network(error)) if error.is_builder() => {
                let unbuilt = Failure::before_request("the request could not be built");
                return Err(Failed::Final(unbuilt));
            }
            Err(HttpTransportError::Network(error)) => {
                return Err(self.lost(Failure::transport(&error), retries_taken));
            }
        };
        let status = response.status();
        if status.is_success() {
            return Ok(Opened { response, hidden });
        }
        let answered = response.headers();
        let answers_retried = self.unanswered_only.is_none();
        if answers_retried
            && self.left(retries_taken)
            && self.retry.should_retry(status, answered, now)
        {
            let wait = self.retry.delay(retries_taken, Some(answered), now);
            return Err(Failed::Again(wait));
        }
        if statuses == Statuses::Every {
            return Ok(Opened { response, hidden });
        }
        // An error body past what a request reads still keeps its status,
        // as Python's client reads the status whatever the body.
        let head = response.headers().clone();
        let body = match read_body(response, self.answer_limit).await {
            Ok(body) => body,
            Err(Unread::TooLong) => Vec::new(),
            Err(Unread::Lost(error, received)) => {
                let cut = Failure::body_cut(&error, Cut::of(&head, received));
                if whole {
                    return Err(self.lost(cut, retries_taken));
                }
                return Err(Failed::Final(cut));
            }
        };
        // A redirect is a failure: it is not followed.
        let failure = if status.is_redirection() {
            Failure::redirect(status.as_u16())
        } else {
            (self.refused)(status.as_u16(), &hidden.bytes(body))
        };
        Err(Failed::Final(failure))
    }
}

/// Whether the server says its answer is JSON.
#[must_use]
pub fn is_json(headers: &HeaderMap) -> bool {
    let kind = headers.get(CONTENT_TYPE);
    let kind = kind.and_then(|value| value.to_str().ok());
    kind.is_some_and(|value| value.trim_start().starts_with("application/json"))
}

/// The body of an answer, within `limit` bytes: [`ANSWER_LIMIT`] unless
/// the provider reads larger answers.
async fn read_body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, Unread> {
    let declared = response.content_length().unwrap_or_default();
    if usize::try_from(declared).map_or(true, |declared| declared > limit) {
        return Err(Unread::TooLong);
    }
    let mut body = Vec::new();
    loop {
        let read = response.chunk().await;
        let read = read.map_err(|error| Unread::Lost(error, body.len() as u64))?;
        let Some(chunk) = read else {
            break;
        };
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(Unread::TooLong);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests;
