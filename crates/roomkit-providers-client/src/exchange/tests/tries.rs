//! The tries of a request: what is tried again, after what wait, and what
//! a body lost while it is read does to its request.

use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::HeaderMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::harness::fake::{Body, Ending, Fake, Reply};
use crate::harness::tls::Authority;
use crate::testing::{client, left, url_on, usual};
use crate::{Call, Client, Cut, Pace};

/// The path a test asks.
const PATH: &str = "/v1/chat/completions";

/// A client that tries a failed request `max_retries` times again and
/// takes no wait: each is kept, in what is returned beside it.
fn keeping_its_waits(max_retries: u32) -> (Client, Arc<Mutex<Vec<Duration>>>) {
    let mut client = client(usual(), max_retries);
    let waits = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&waits);
    client.set_pace(Pace {
        now: Arc::new(|| 0.0),
        wait: Arc::new(move |wait| {
            kept.lock().unwrap().push(wait);
            Box::pin(std::future::ready(()))
        }),
    });
    (client, waits)
}

/// An answer of HTTP `status` whose body starts, then is lost with its
/// connection.
fn lost(status: u16) -> Reply {
    Reply::Answer {
        status,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Reads(vec![b"{\"error\": ".to_vec()], Ending::Lost),
    }
}

// A whole answer is read inside its try: a body lost while it is read is
// tried again, that of a refusal as that of an answer.
#[tokio::test]
async fn a_body_lost_while_an_answer_is_read_whole_is_tried_again() {
    for status in [200, 400] {
        let fake = Fake::serving(vec![lost(status), Reply::json(200, "{}")]).await;
        let (client, waits) = keeping_its_waits(1);
        let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
        let call = Call {
            url: &url,
            headers: &headers,
            body: Some(b"{}"),
            token: None,
        };
        let (body, json) = client.send(call).await.unwrap();
        assert_eq!(
            (body.as_slice(), json),
            (b"{}".as_slice(), true),
            "{status}"
        );
        let tried = (fake.seen().len(), waits.lock().unwrap().len());
        assert_eq!(tried, (2, 1), "{status}");
    }
}

// A stream is tried until the head of its answer came, never after: the
// body of a refusal is read outside its tries, as Python's client reads
// it, and one lost while it is read fails the request with no other try.
#[tokio::test]
async fn the_body_of_a_refused_stream_lost_while_it_is_read_is_not_tried_again() {
    let fake = Fake::serving(vec![lost(400), Reply::json(200, "{}")]).await;
    let (client, waits) = keeping_its_waits(1);
    let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
    let call = Call {
        url: &url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    let error = left(&client.stream(call).await.unwrap_err());
    assert_eq!(
        (error.message.as_str(), error.retryable, error.status_code),
        ("the connection to the provider failed", true, None)
    );
    let tried = (fake.seen().len(), waits.lock().unwrap().len());
    assert_eq!(tried, (1, 0));
}

// A stream has as many tries as an answer asked whole: its first try is
// tried again after the first backoff, half a second or up to a quarter
// less.
#[tokio::test]
async fn a_stream_is_tried_again_until_the_head_of_its_answer_came() {
    let stream = Reply::stream(vec![b"data: one\n\n".to_vec()], Ending::Ends);
    let fake = Fake::serving(vec![Reply::json(500, "{}"), stream]).await;
    let (client, waits) = keeping_its_waits(1);
    let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
    let call = Call {
        url: &url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    let mut streamed = client.stream(call).await.unwrap();
    assert_eq!(streamed.next().await.unwrap().as_deref(), Some("one"));
    let waits = waits.lock().unwrap().clone();
    assert_eq!(waits.len(), 1);
    assert!((0.375..=0.5).contains(&waits[0].as_secs_f64()), "{waits:?}");
}

// The wait an answer asks for is the one taken before the next try.
#[tokio::test]
async fn the_wait_an_answer_asks_for_is_the_one_taken() {
    let asking = Reply::Answer {
        status: 429,
        headers: vec![("retry-after".to_owned(), "3".to_owned())],
        body: Body::Whole(Vec::new()),
    };
    let fake = Fake::serving(vec![asking, Reply::json(200, "{}")]).await;
    let (client, waits) = keeping_its_waits(1);
    let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
    let call = Call {
        url: &url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    client.send(call).await.unwrap();
    assert_eq!(*waits.lock().unwrap(), [Duration::from_secs(3)]);
}

// What a failed transport was is kept for the provider: a request whose
// connection could not be made never left; one whose answer was lost had
// left (RFC §25.2), and how far its answer came: a body cut after the
// head says how its head framed it, and what came of it; an error the
// system numbers (a reset, a refusal) carries its number; a connection
// lost during its TLS greeting says so. Each is named, and a delivery
// provider words it, as Python's: the class of what httpx2 raises for it on
// a real connection, and `str()` of it, or the class's name where it has
// none (RMK-2469).
#[tokio::test]
async fn a_transport_failure_says_how_far_its_request_went() {
    let reset = ErrorKind::ConnectionReset;
    let fake = Fake::serving(vec![Reply::Refused, lost(200), Reply::Reset]).await;
    let (client, _) = keeping_its_waits(0);
    let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
    let call = |url| Call {
        url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    let transport = |unsent, cut| crate::Transport {
        unsent,
        timed_out: false,
        cut,
        os_error: None,
        greeting_lost: false,
    };
    let exit = crate::harness::exit("test", []);
    let mut worded = Vec::new();
    let mut word = |failure: &crate::Failure| {
        let class = crate::failure::httpx_raised(failure.transport_of().unwrap()).class;
        let result = crate::delivery::unanswered(&exit, failure);
        worded.push((class, result.error.unwrap_or_default()));
    };
    let disconnected = client.send(call(&url)).await.unwrap_err();
    word(&disconnected);
    assert_eq!(disconnected.transport_of(), Some(transport(false, None)));
    let chunked = client.send(call(&url)).await.unwrap_err();
    word(&chunked);
    let chunked_cut = transport(false, Some(Cut::Chunked));
    assert_eq!(chunked.transport_of(), Some(chunked_cut));
    let was_reset = client.send(call(&url)).await.unwrap_err();
    word(&was_reset);
    let was_reset = was_reset.transport_of();
    let code = was_reset.and_then(|transport| transport.os_error).unwrap();
    assert_eq!(std::io::Error::from_raw_os_error(code).kind(), reset);
    assert_eq!(
        was_reset,
        Some(crate::Transport {
            os_error: Some(code),
            ..transport(false, None)
        })
    );
    // A body whose head declares its length, cut before it is whole: its
    // connection closed, then reset.
    let (cut_url, served) = cutting_a_body(false).await;
    let length = client.send(call(&cut_url)).await.unwrap_err();
    word(&length);
    served.await.unwrap();
    let (reset_url, served) = cutting_a_body(true).await;
    let length_reset = client.send(call(&reset_url)).await.unwrap_err();
    word(&length_reset);
    served.await.unwrap();
    assert!(length_reset.transport_of().unwrap().os_error.is_some());
    let length_cut = Cut::Length {
        received: 10,
        expected: 20,
    };
    assert_eq!(
        length.transport_of(),
        Some(transport(false, Some(length_cut)))
    );
    // A port bound and not listening, held to the test's end, refuses the
    // connection; no other test's fake takes it.
    let unlistened = tokio::net::TcpSocket::new_v4().unwrap();
    unlistened.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let closed = unlistened.local_addr().unwrap();
    let refused_url = reqwest::Url::parse(&format!("http://{closed}{PATH}")).unwrap();
    let refused = client.send(call(&refused_url)).await.unwrap_err();
    word(&refused);
    let refused = refused.transport_of().unwrap();
    let code = refused.os_error.unwrap();
    let refusal = std::io::Error::from_raw_os_error(code).kind();
    assert_eq!(refusal, ErrorKind::ConnectionRefused);
    assert_eq!(
        refused,
        crate::Transport {
            os_error: Some(code),
            ..transport(true, None)
        }
    );
    for failure in greetings_failed(&client).await {
        word(&failure);
    }
    // What httpx2 2.17.1 raises for each on a real connection, and its
    // words, which Python's delivery providers write (probe of RMK-2469):
    // a reset, and a greeting lost, have none, and are written by their
    // class's name. A certificate refused keeps the client's words.
    let cut = "peer closed connection without sending complete message body";
    let closed = "RemoteProtocolError";
    let untrusted = "the provider's certificate is not trusted";
    assert_eq!(
        worded,
        [
            (
                closed,
                "Server disconnected without sending a response.".to_owned()
            ),
            (closed, format!("{cut} (incomplete chunked read)")),
            ("ReadError", "ReadError".to_owned()),
            (closed, format!("{cut} (received 10 bytes, expected 20)")),
            ("ReadError", "ReadError".to_owned()),
            ("ConnectError", "All connection attempts failed".to_owned()),
            ("ConnectError", "ConnectError".to_owned()),
            ("ConnectError", "ConnectError".to_owned()),
            ("ConnectError", untrusted.to_owned()),
        ]
    );
}

/// What `client` fails with, sending to a TLS greeting its peer resets, to
/// one it closes, once its hello is read, then to a server whose
/// certificate it does not trust: each a request that never left, the
/// first two with their greeting lost.
async fn greetings_failed(client: &Client) -> Vec<crate::Failure> {
    let headers = HeaderMap::new();
    let mut failed = Vec::new();
    for reset in [true, false] {
        let (url, served) = ending_a_greeting(reset).await;
        let call = Call {
            url: &url,
            headers: &headers,
            body: Some(b"{}"),
            token: None,
        };
        let lost = client.send(call).await.unwrap_err();
        served.await.unwrap();
        let transport = lost.transport_of().unwrap();
        assert!(transport.unsent && transport.greeting_lost);
        assert_eq!(transport.os_error.is_some(), reset);
        failed.push(lost);
    }
    let untrusted = Authority::new().serving(&["127.0.0.1"]);
    let untrusted = Fake::serving_tls(vec![Reply::json(200, "{}")], untrusted).await;
    let url = format!("https://{}{PATH}", untrusted.address);
    let url = reqwest::Url::parse(&url).unwrap();
    let call = Call {
        url: &url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    let refused = client.send(call).await.unwrap_err();
    let transport = refused.transport_of().unwrap();
    assert!(transport.unsent && !transport.greeting_lost && transport.os_error.is_none());
    failed.push(refused);
    failed
}

/// A server that reads the hello of a client's TLS greeting, then resets
/// its connection where `reset`, else closes it; the HTTPS URL it is
/// reached at, and its task.
async fn ending_a_greeting(reset: bool) -> (reqwest::Url, tokio::task::JoinHandle<()>) {
    let greeting = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = greeting.local_addr().unwrap();
    let served = tokio::spawn(async move {
        let (mut socket, _) = greeting.accept().await.unwrap();
        let mut hello = vec![0; 4096];
        let _ = socket.read(&mut hello).await.unwrap();
        if reset {
            socket.set_zero_linger().unwrap();
        }
    });
    let url = reqwest::Url::parse(&format!("https://{address}{PATH}")).unwrap();
    (url, served)
}

/// A server that answers once with a body whose head declares 20 bytes, and
/// cuts it after 10 by closing its connection, or resetting it where
/// `reset`; the URL it is reached at, and its task.
async fn cutting_a_body(reset: bool) -> (reqwest::Url, tokio::task::JoinHandle<()>) {
    let cutting = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = cutting.local_addr().unwrap();
    let served = tokio::spawn(async move {
        let (mut socket, _) = cutting.accept().await.unwrap();
        let mut read = vec![0; 4096];
        let _ = socket.read(&mut read).await.unwrap();
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 20\r\n\r\n";
        socket
            .write_all(format!("{head}{{\"error\": ").as_bytes())
            .await
            .unwrap();
        if reset {
            socket.flush().await.unwrap();
            socket.set_zero_linger().unwrap();
        }
    });
    let url = reqwest::Url::parse(&format!("http://{address}{PATH}")).unwrap();
    (url, served)
}

// A provider that reads every status itself is handed each answer whole: a
// refusal and a redirect too, never followed. A status the retry rule names
// is still tried again while a try is left.
#[tokio::test]
async fn an_answer_of_any_status_is_handed_on_whole() {
    let redirect = Reply::Answer {
        status: 302,
        headers: vec![(
            "location".to_owned(),
            "https://elsewhere.example/".to_owned(),
        )],
        body: Body::Whole(Vec::new()),
    };
    let replies = vec![
        Reply::json(400, r#"{"errors": []}"#),
        redirect,
        Reply::json(503, "{}"),
        Reply::json(202, "{}"),
    ];
    let fake = Fake::serving(replies).await;
    let (client, waits) = keeping_its_waits(1);
    let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
    let call = Call {
        url: &url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    let refused = client.answer(call).await.unwrap();
    assert_eq!(
        (refused.status, refused.body.as_slice()),
        (400, br#"{"errors": []}"#.as_slice())
    );
    let redirected = client.answer(call).await.unwrap();
    assert_eq!(redirected.status, 302);
    assert_eq!(redirected.headers["location"], "https://elsewhere.example/");
    let retried = client.answer(call).await.unwrap();
    assert_eq!(retried.status, 202);
    assert_eq!(waits.lock().unwrap().len(), 1, "the 503 was tried again");
    assert_eq!(fake.seen().len(), 4);
}

// A request whose answer does not come in time says so: a delivery
// provider words it `timeout`, as Python's.
#[tokio::test(start_paused = true)]
async fn a_request_that_outlasts_its_timeout_says_it_timed_out() {
    let fake = Fake::serving(vec![Reply::Silent]).await;
    let timeouts = crate::Timeouts::new(Duration::from_millis(50), Duration::from_secs(5)).unwrap();
    let client = client(timeouts, 0);
    let (url, headers) = (url_on(&fake, PATH), HeaderMap::new());
    let call = Call {
        url: &url,
        headers: &headers,
        body: Some(b"{}"),
        token: None,
    };
    let failed = client.answer(call).await.unwrap_err();
    let timed_out = crate::Transport {
        unsent: false,
        timed_out: true,
        cut: None,
        os_error: None,
        greeting_lost: false,
    };
    assert_eq!(failed.transport_of(), Some(timed_out));
}
