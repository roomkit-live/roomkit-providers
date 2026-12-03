//! The relay's HTTP bridge: buzzkit's `post_event`, a signed event posted
//! to `POST {relay}/events` with its NIP-98 authorization, on the HTTP
//! client every provider of this repository shares.
//!
//! A failure is worded as Python's provider words what buzzkit raised:
//! the words of the exception, or the name of its type where it has none.
//! A proxy variable httpx refuses fails each post in httpx's words, as
//! RoomKit's provider masks them; one it takes is handed to the client as
//! httpx writes it again ([`refused`]).

use std::time::Duration;

use nostr::{Event, JsonUtil as _};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use roomkit_providers_client::retry::{Past, Rule};
use roomkit_providers_client::{
    Call, Client, Cut, Exit, Failure, Settings, Timeouts, Transport, tried_again,
};
use serde_json::Value;

use crate::PROVIDER;
use crate::events::Signer;
use crate::relay::reach::environment;

mod httpx_url;
mod refused;

/// buzzkit's timeout of every phase of a request to the bridge.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);

/// No request is tried again: httpx's client tries none.
const RETRY: Rule = Rule {
    longest_asked: 0.0,
    past_it: Past::Final,
};

/// The relay's URL as its HTTP bridge is reached: buzzkit's `_to_http`,
/// without a trailing `/`, `ws` for `http` and `wss` for `https`.
pub(crate) fn to_http(relay_url: &str) -> String {
    let url = relay_url.trim_end_matches('/');
    if let Some(rest) = url.strip_prefix("wss://") {
        return format!("https://{rest}");
    }
    if let Some(rest) = url.strip_prefix("ws://") {
        return format!("http://{rest}");
    }
    url.to_owned()
}

/// The relay's URL as its WebSocket is reached: buzzkit's `_to_ws`.
pub(crate) fn to_ws(relay_url: &str) -> String {
    let url = relay_url.trim_end_matches('/');
    if let Some(rest) = url.strip_prefix("https://") {
        return format!("wss://{rest}");
    }
    if let Some(rest) = url.strip_prefix("http://") {
        return format!("ws://{rest}");
    }
    url.to_owned()
}

/// The HTTP bridge of a relay.
#[derive(Clone, Debug)]
pub(crate) struct Bridge {
    /// The client and where events are posted; else what fails each post
    /// in their place, as buzzkit's post fails, which builds its httpx
    /// client at each post: a proxy variable httpx refuses, in its words;
    /// an HTTP client the environment does not let build otherwise, in the
    /// client's; or a URL httpx refuses to send to, in its words.
    posting: Result<Posting, String>,
}

/// The client a bridge posts on, and where.
#[derive(Clone, Debug)]
struct Posting {
    client: Client,
    events: Events,
}

/// `{relay}/events`, and what its failures may not repeat.
#[derive(Clone, Debug)]
struct Events {
    url: reqwest::Url,
    exit: Exit,
}

impl Bridge {
    /// The bridge of the relay `relay_url`, whose failures repeat nothing
    /// of `secret`. An HTTP client the environment does not let build (a
    /// proxy variable that does not read, a certificate file that holds
    /// none) fails each post, not the bridge.
    pub(crate) fn new(relay_url: &str, secret: &str) -> Self {
        Self::reading_for(relay_url, secret, TIMEOUT)
    }

    /// The bridge of the relay `relay_url` as [`new`](Self::new) makes it,
    /// each phase of a request waited for `read` at most, in place of
    /// buzzkit's 20 seconds, in the environment now.
    pub(crate) fn reading_for(relay_url: &str, secret: &str, read: Duration) -> Self {
        Self::reading_for_in(environment(), relay_url, secret, read)
    }

    /// The bridge [`reading_for`](Self::reading_for) makes, in the
    /// environment of `variables`, an environment's in its order: they are
    /// read once, for httpx's verdict on their proxies, whose words fail
    /// each post where it refuses one, and by the client, which is handed
    /// the proxies as httpx writes them again.
    pub(crate) fn reading_for_in(
        variables: Vec<(String, String)>,
        relay_url: &str,
        secret: &str,
        read: Duration,
    ) -> Self {
        let posting = refused::as_httpx_reads(variables).and_then(|variables| {
            let client = client_reading_for(read, variables)?;
            let url = events_url(&format!("{}/events", to_http(relay_url)))?;
            let exit = client.exit(PROVIDER, [secret.to_owned()], [], &url);
            Ok(Posting {
                client,
                events: Events { url, exit },
            })
        });
        Self { posting }
    }

    /// Whether the bridge posts: else each post fails at once.
    #[cfg(test)]
    pub(crate) fn posts(&self) -> bool {
        self.posting.is_ok()
    }

    /// The client the bridge's requests are sent on.
    #[cfg(test)]
    pub(crate) fn client_mut(&mut self) -> &mut Client {
        &mut self.posting.as_mut().expect("the bridge posts").client
    }

    /// Sends the bridge's requests to `fake`, over plain HTTP, to the path
    /// they had: a test's fake of the relay.
    #[cfg(test)]
    pub(crate) fn point_at(&mut self, fake: std::net::SocketAddr) {
        let Posting { client, events } = self.posting.as_mut().expect("the bridge posts");
        let moved = client.pointed_at([&mut events.url], fake);
        assert!(moved, "the bridge is pointed at the fake");
    }

    /// Sends the bridge's requests to `fake`, over plain HTTP, to the path
    /// they had, through the proxies the bridge was built with: a test's
    /// fake of the relay, behind the proxies of a case's environment.
    #[cfg(test)]
    pub(crate) fn aim_at(&mut self, fake: std::net::SocketAddr) {
        let url = &mut self.posting.as_mut().expect("the bridge posts").events.url;
        let moved = url.set_scheme("http").is_ok()
            && url.set_ip_host(fake.ip()).is_ok()
            && url.set_port(Some(fake.port())).is_ok();
        assert!(moved, "the bridge is aimed at the fake");
    }

    /// Posts `event`, signed by `signer`, and reads the bridge's answer:
    /// buzzkit's `post_event`.
    ///
    /// # Errors
    ///
    /// The words of what buzzkit raises: a refusal (`HTTP bridge error
    /// <status> on <path>: <body>`), an answer that is no JSON, a request
    /// that got no answer.
    pub(crate) async fn posted(&self, signer: &Signer, event: &Event) -> Result<Value, String> {
        let Posting { client, events } = self.posting.as_ref().map_err(Clone::clone)?;
        let Events { url, exit } = events;
        let body = event.as_json().into_bytes();
        let authorization = signer.http_authorization("POST", url.as_str(), &body)?;
        let headers = headers_of(&authorization)?;
        let call = Call {
            url,
            headers: &headers,
            body: Some(&body),
            token: None,
        };
        let answered = client.answer(call).await;
        let answered = answered.map_err(|failure| words_of(exit, &failure))?;
        if answered.status >= 400 {
            let text = String::from_utf8_lossy(&answered.body);
            let status = answered.status;
            return Err(format!(
                "HTTP bridge error {status} on {}: {text}",
                url.path()
            ));
        }
        serde_json::from_slice(&answered.body).map_err(|error| undecoded(&answered.body, &error))
    }
}

/// The HTTP client a bridge posts on, each phase of a request waited for
/// `read` at most, in the environment of `variables`; else the words of
/// why the environment does not let it build.
fn client_reading_for(read: Duration, variables: Vec<(String, String)>) -> Result<Client, String> {
    let unbuilt = |failure: Failure| crate::unbuilt(&failure).message;
    let settings = Settings {
        timeouts: Timeouts::new(read, read).map_err(unbuilt)?,
        max_retries: 0,
        retry: RETRY,
        // Every status is read here, as buzzkit's `_checked` reads it.
        refused: |status, _| Failure::unbuilt(if status >= 400 { "refused" } else { "" }),
        tried_again: tried_again!("roomkit::providers::buzz"),
    };
    Client::new_in(settings, variables).map_err(unbuilt)
}

/// What Python's provider says of a request that got no answer: the words
/// of what httpx raises, or its type's name where it has none.
fn words_of(exit: &Exit, failure: &Failure) -> String {
    match failure.transport_of() {
        Some(transport) => transport_words(transport),
        None => exit.leave(failure).message,
    }
}

/// The URL `written` names, as httpx reads a request's: one that is no
/// HTTP URL is refused in its words.
fn events_url(written: &str) -> Result<reqwest::Url, String> {
    let Ok(url) = reqwest::Url::parse(written) else {
        return Err("Request URL is missing an 'http://' or 'https://' protocol.".to_owned());
    };
    match url.scheme() {
        "http" | "https" => Ok(url),
        scheme => Err(format!(
            "Request URL has an unsupported protocol '{scheme}://'."
        )),
    }
}

/// What Python says of an answer that is no JSON: `json`'s words where
/// its body starts with no JSON value, which a page or a word does
/// (`Expecting value: line 1 column 1 (char 0)`); serde's of any other.
fn undecoded(body: &[u8], error: &serde_json::Error) -> String {
    let text = String::from_utf8_lossy(body);
    let blank = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
    let at = text.chars().take_while(|c| blank(*c)).count();
    let first = text.chars().nth(at);
    let starts_a_value = first.is_some_and(|c| "\"{[-0123456789ntfNI".contains(c));
    if starts_a_value {
        return format!("the bridge's answer is no JSON: {error}");
    }
    // Python's line and column of the character at `at`.
    let before: Vec<char> = text.chars().take(at).collect();
    let line = 1 + before.iter().filter(|c| **c == '\n').count();
    let column = before.iter().rev().take_while(|c| **c != '\n').count() + 1;
    format!("Expecting value: line {line} column {column} (char {at})")
}

/// The headers of a post: its authorization, its body's type, and httpx's
/// `Accept`.
fn headers_of(authorization: &str) -> Result<HeaderMap, String> {
    let authorization = HeaderValue::from_str(authorization).map_err(|error| error.to_string())?;
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, authorization);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    Ok(headers)
}

/// What Python's provider says of what httpx raises with no words: the
/// exception's type, which its result names (`exception_text`).
const CONNECT_TIMEOUT: &str = "ConnectTimeout";
const READ_TIMEOUT: &str = "ReadTimeout";
const READ_ERROR: &str = "ReadError";

/// The words `str()` writes of what a post that failed `failed` raised:
/// none for an exception of httpx that has none, which `failed` names by
/// its type. Python's provider warns of a post in those words.
pub(crate) fn str_of(failed: &str) -> &str {
    if [CONNECT_TIMEOUT, READ_TIMEOUT, READ_ERROR].contains(&failed) {
        ""
    } else {
        failed
    }
}

/// The words of what httpx raises for a transport that failed `transport`'s
/// way: a connection refused, timed out, lost before the answer's head or
/// while its body was read, or reset.
fn transport_words(transport: Transport) -> String {
    let words = match (transport.timed_out, transport.unsent, transport.cut) {
        (true, true, _) => CONNECT_TIMEOUT,
        (true, false, _) => READ_TIMEOUT,
        (false, true, _) => "All connection attempts failed",
        (false, false, Some(Cut::Length { received, expected })) => {
            return format!(
                "peer closed connection without sending complete message body (received \
                 {received} bytes, expected {expected})"
            );
        }
        (false, false, Some(Cut::Chunked)) => {
            "peer closed connection without sending complete message body (incomplete chunked \
             read)"
        }
        (false, false, Some(Cut::Unframed) | None) if transport.os_error.is_some() => READ_ERROR,
        (false, false, Some(Cut::Unframed) | None) => {
            "Server disconnected without sending a response."
        }
    };
    words.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{to_http, to_ws, undecoded};

    #[test]
    fn an_answer_that_is_no_json_is_worded_as_python_s() {
        let said = |body: &str| {
            let error = serde_json::from_str::<serde_json::Value>(body).unwrap_err();
            undecoded(body.as_bytes(), &error)
        };
        assert_eq!(said(""), "Expecting value: line 1 column 1 (char 0)");
        assert_eq!(
            said(" \n <html>"),
            "Expecting value: line 2 column 2 (char 3)"
        );
        assert!(said("{\"a\"").starts_with("the bridge's answer is no JSON: "));
    }

    #[test]
    fn the_relay_s_url_names_both_doors() {
        assert_eq!(to_http("wss://relay.example/"), "https://relay.example");
        assert_eq!(
            to_http("ws://127.0.0.1:1/relay"),
            "http://127.0.0.1:1/relay"
        );
        assert_eq!(to_ws("https://relay.example//"), "wss://relay.example");
        assert_eq!(to_ws("http://127.0.0.1:1"), "ws://127.0.0.1:1");
        assert_eq!(to_ws("wss://relay.example"), "wss://relay.example");
    }
}
