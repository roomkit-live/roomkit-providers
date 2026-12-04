//! The behaviours the recorded cases do not hold: a provider over a
//! source gone, a source dropped once started, a bridge nothing listens
//! on, a relay that stops answering pings, a source started twice, the
//! seams a binding drives a source through; and in `waits`, the waits
//! websockets and buzzkit bound.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{FutureExt as _, SinkExt as _, StreamExt as _};
use roomkit::providers::buzz::BuzzRelayProvider as _;
use roomkit_core::model::{
    ChannelId, ChannelType, EventContent, EventSource, RoomEvent, RoomId, TextContent,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::bridge::Bridge;
use crate::relay::pace::{Pace, Waiting};
use crate::replay::RELAY_CHANNEL;
use crate::{Buzz, BuzzConfig, BuzzEvent, BuzzLog, BuzzRelay, RelayStatus};

mod waits;

/// The fixtures' fixed test key of the agent.
const AGENT_KEY: &str = "704a811c0ff7b229a1eff7c93f1ee8bc56df68bef79381b079d24f45b582d0f7";

fn relay_at(relay_url: &str, config: impl FnOnce(&mut BuzzConfig)) -> BuzzRelay {
    let mut built = BuzzConfig::new(relay_url, AGENT_KEY);
    config(&mut built);
    BuzzRelay::new(built, ChannelId::new("buzz").unwrap(), RELAY_CHANNEL).unwrap()
}

fn agent_says(text: &str) -> RoomEvent {
    let source = EventSource::new(ChannelId::new("agent").unwrap(), ChannelType::AI);
    let content = EventContent::Text(TextContent::new(text));
    RoomEvent::new(RoomId::new("room-1").unwrap(), source, content)
}

/// A port nothing listens on.
async fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test]
async fn a_provider_over_a_source_gone_sends_nothing() {
    let relay = relay_at("ws://127.0.0.1:9", |_| {});
    let provider = Buzz::new(&relay);
    drop(relay);
    let sent = provider
        .send(&agent_says("hello"), RELAY_CHANNEL)
        .await
        .unwrap();
    assert_eq!(sent.error.as_deref(), Some("buzz_not_ready"));
    let reacted = provider.send_reaction(&"ab".repeat(32), "+").await.unwrap();
    assert_eq!(reacted.error.as_deref(), Some("buzz_not_ready"));
}

/// A relay that authenticates the agent, and accepts each event it
/// publishes where it `accepts_events`, else answers none: each frame it
/// read is handed to `read`, a close as `{"close": code}`, until the
/// connection ends.
async fn reading_relay(
    listener: TcpListener,
    read: mpsc::UnboundedSender<Value>,
    accepts_events: bool,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let challenge = json!(["AUTH", "challenge"]).to_string();
    socket.send(Message::text(challenge)).await.unwrap();
    while let Some(Ok(message)) = socket.next().await {
        let frame: Value = match message {
            Message::Text(text) => serde_json::from_str(text.as_str()).unwrap(),
            Message::Close(Some(close)) => json!({"close": u16::from(close.code)}),
            Message::Close(None)
            | Message::Binary(_)
            | Message::Ping(_)
            | Message::Pong(_)
            | Message::Frame(_) => continue,
        };
        if frame[0] == "AUTH" || (frame[0] == "EVENT" && accepts_events) {
            let ok = json!(["OK", frame[1]["id"], true, ""]).to_string();
            drop(socket.send(Message::text(ok)).await);
        }
        drop(read.send(frame));
    }
}

// A dropped source cannot say its goodbye: it closes its connection, and
// its presence heartbeat ends with it, even while it waits for the answer
// to an online the relay never gives.
#[tokio::test]
async fn a_dropped_source_closes_its_connection_and_sends_no_more() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (read, mut frames) = mpsc::unbounded_channel();
    let connection = tokio::spawn(reading_relay(listener, read, false));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
    });
    let provider = Buzz::new(&relay);
    let _events = relay.start().unwrap();
    while frames.recv().await.unwrap()[1]["kind"] != 20001 {}
    drop(relay);
    let closed = tokio::time::timeout(Duration::from_secs(5), connection).await;
    assert!(
        closed.is_ok(),
        "the dropped source keeps its connection open"
    );
    let sent = provider
        .send(&agent_says("hello"), RELAY_CHANNEL)
        .await
        .unwrap();
    assert_eq!(sent.error.as_deref(), Some("buzz_not_ready"));
}

// A binding whose start was cancelled closes the connection as Python's
// cancelled start closes its client: no offline, no end of the
// subscription, a close with 1000.
#[tokio::test]
async fn a_closed_source_says_no_goodbye() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (read, mut frames) = mpsc::unbounded_channel();
    let connection = tokio::spawn(reading_relay(listener, read, true));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
        config.leave_on_stop = true;
    });
    let _events = relay.start().unwrap();
    while frames.recv().await.unwrap()[1]["kind"] != 20001 {}
    relay.close().await;
    connection.await.unwrap();
    let mut after = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        after.push(frame);
    }
    assert_eq!(after, [json!({"close": 1000})]);
}

// A stop whose caller stops waiting once it began runs to its end: the
// goodbye said and the connection closed with 1000, as Python's stop
// closes its client however its stop ends.
#[tokio::test]
async fn a_stop_cut_once_begun_says_its_goodbye_and_closes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (read, mut frames) = mpsc::unbounded_channel();
    let connection = tokio::spawn(reading_relay(listener, read, true));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
    });
    let _events = relay.start().unwrap();
    while frames.recv().await.unwrap()[1]["kind"] != 20001 {}
    // Polled once, the stop begins; its caller waits no more.
    let cut = relay.stop().now_or_never();
    assert!(cut.is_none(), "the stop ended before it was cut");
    connection.await.unwrap();
    let mut after = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        after.push(frame);
    }
    let said: Vec<&Value> = after
        .iter()
        .map(|frame| {
            let content = &frame[1]["content"];
            if content.is_null() {
                &frame[0]
            } else {
                content
            }
        })
        .collect();
    assert_eq!(said, [&json!("offline"), &json!("CLOSE"), &Value::Null]);
    assert_eq!(after.last(), Some(&json!({"close": 1000})));
}

// A stop whose caller was cut is closed now, as Python's stop cancelled
// during its goodbye closes its client: the offline the relay never
// answers is awaited no more, the subscription ends and the connection
// closes with 1000, all before close_now returns.
#[tokio::test]
async fn a_stop_closed_now_skips_the_rest_of_its_goodbye() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (read, mut frames) = mpsc::unbounded_channel();
    let connection = tokio::spawn(reading_relay(listener, read, false));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
    });
    let _events = relay.start().unwrap();
    while frames.recv().await.unwrap()[1]["kind"] != 20001 {}
    drop(relay.stopping());
    while frames.recv().await.unwrap()[1]["content"] != "offline" {}
    let closed = tokio::time::timeout(Duration::from_secs(5), relay.close_now()).await;
    assert!(closed.is_ok(), "the stop waits for the offline's answer");
    let mut after = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        after.push(frame);
    }
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0][0], "CLOSE");
    assert_eq!(after[1], json!({"close": 1000}));
    connection.await.unwrap();
}

// The replay serves a refusal as a connection lost: a bridge nothing
// listens on is refused in httpx's words, and Python's provider warns of
// it, as of each request that failed.
#[tokio::test]
async fn a_bridge_nothing_listens_on_is_refused_in_httpx_words() {
    let relay = relay_at(&format!("ws://127.0.0.1:{}", closed_port().await), |_| {});
    let provider = Buzz::new(&relay);
    let sent = provider
        .send(&agent_says("hello"), RELAY_CHANNEL)
        .await
        .unwrap();
    assert!(!sent.success);
    assert_eq!(
        sent.error.as_deref(),
        Some("All connection attempts failed")
    );
    let refused = "All connection attempts failed";
    let (_, warning) = provider
        .send_warned(&agent_says("hello"), RELAY_CHANNEL)
        .await
        .unwrap();
    assert_eq!(warning, Some(format!("Buzz send failed: {refused}")));
    let target = "ab".repeat(32);
    let (_, warning) = provider.send_reaction_warned(&target, "+").await.unwrap();
    assert_eq!(warning, Some(format!("Buzz reaction failed: {refused}")));
    let (_, warning) = provider.remove_reaction_warned(&target).await.unwrap();
    assert_eq!(
        warning,
        Some(format!("Buzz reaction removal failed: {refused}"))
    );
    let (_, warning) = provider
        .send_warned(&agent_says(""), RELAY_CHANNEL)
        .await
        .unwrap();
    assert_eq!(warning, None, "an empty message is no failed request");
}

/// A bridge that reads each request, then holds its connection with no
/// answer, or resets it where it `resets`.
async fn wordless_bridge(listener: TcpListener, resets: bool) {
    let mut held = Vec::new();
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        drop(stream.read(&mut [0; 4096]).await);
        if resets {
            stream.set_zero_linger().unwrap();
        } else {
            held.push(stream);
        }
    }
}

// httpx's ReadTimeout and ReadError, and the ConnectError of a TLS greeting
// its peer reset, have no words: the result names their type, as Python's
// `exception_text` does, and Python's provider warns of the post in their
// words, `str()` of the exception, which are none (RMK-2469).
#[tokio::test]
async fn a_post_that_failed_with_no_words_is_warned_of_with_none() {
    let cases = [
        ("ws", false, "ReadTimeout"),
        ("ws", true, "ReadError"),
        ("wss", true, "ConnectError"),
    ];
    for (scheme, resets, named) in cases {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("{scheme}://127.0.0.1:{port}");
        tokio::spawn(wordless_bridge(listener, resets));
        let mut relay = relay_at(&url, |_| {});
        let read = Duration::from_millis(50);
        relay.agent_mut().bridge = Bridge::reading_for(&url, AGENT_KEY, read);
        let provider = Buzz::new(&relay);
        let (sent, warning) = provider
            .send_warned(&agent_says("hello"), RELAY_CHANNEL)
            .await
            .unwrap();
        assert_eq!(sent.error.as_deref(), Some(named));
        assert_eq!(warning.as_deref(), Some("Buzz send failed: "));
    }
}

/// A proxy that reads one request, answers it as the bridge accepts an
/// event, and hands the request's head.
async fn proxy_answering(listener: &TcpListener) -> String {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut read = Vec::new();
    let mut buffer = [0; 4096];
    let head_end = loop {
        if let Some(at) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let count = stream.read(&mut buffer).await.unwrap();
        assert!(count > 0, "the request ends before its head");
        read.extend_from_slice(&buffer[..count]);
    };
    let head = String::from_utf8_lossy(&read[..head_end]).into_owned();
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().unwrap())
    });
    while read.len() < head_end + length.unwrap_or(0) {
        let count = stream.read(&mut buffer).await.unwrap();
        read.extend_from_slice(&buffer[..count]);
    }
    let body = r#"{"event_id": "posted", "accepted": true, "message": ""}"#;
    let answer = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(answer.as_bytes()).await.unwrap();
    head
}

// httpx reads a proxy's port as Python's `int` reads it, a sign, a space
// or an underscore in it, and posts through the proxy at its number, given
// the user information as its credentials: the client is handed the proxy
// as httpx writes it again.
#[tokio::test]
async fn a_proxy_whose_port_python_reads_is_posted_through_at_its_number() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let relay_url = "ws://relay.invalid";
    for (name, proxy) in [
        (
            "HTTP_PROXY",
            format!("http://us%65r:p%40ss@127.0.0.1:+{port}"),
        ),
        ("ALL_PROXY", format!("http://user:p@ss@127.0.0.1:0_{port}")),
        ("http_proxy", format!("user:p%40ss@127.0.0.1: {port}")),
    ] {
        let variables = vec![(name.to_owned(), proxy.clone())];
        let mut relay = relay_at(relay_url, |_| {});
        let read = Duration::from_secs(5);
        relay.agent_mut().bridge = Bridge::reading_for_in(variables, relay_url, AGENT_KEY, read);
        let provider = Buzz::new(&relay);
        let hello = agent_says("hello");
        let answered = tokio::time::timeout(Duration::from_secs(10), proxy_answering(&listener));
        let (sent, head) = tokio::join!(provider.send(&hello, RELAY_CHANNEL), answered);
        let sent = sent.unwrap();
        let head = head.unwrap_or_else(|_| panic!("{proxy}: the proxy got no request: {sent:?}"));
        assert!(sent.success, "{proxy}");
        assert!(
            head.starts_with("POST http://relay.invalid/events HTTP/1.1\r\n"),
            "{head}"
        );
        let credentials = "proxy-authorization: Basic dXNlcjpwQHNz\r\n";
        assert!(
            head.to_ascii_lowercase()
                .contains(&credentials.to_ascii_lowercase()),
            "{head}"
        );
    }
}

#[tokio::test]
async fn a_source_is_started_once() {
    let relay = relay_at(&format!("ws://127.0.0.1:{}", closed_port().await), |_| {});
    let _events = relay.start().unwrap();
    let again = relay.start().unwrap_err();
    assert_eq!(again.message, "the source is started already");
    relay.stop().await;
}

/// A relay that closes with 1008, the community deleted, once the agent
/// sent its AUTH.
async fn deleted_community(listener: TcpListener) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let challenge = json!(["AUTH", "challenge"]).to_string();
    socket.send(Message::text(challenge)).await.unwrap();
    drop(socket.next().await);
    let close = CloseFrame {
        code: CloseCode::Policy,
        reason: "".into(),
    };
    drop(socket.close(Some(close)).await);
    while socket.next().await.is_some() {}
}

// Python's stop() sets the status alone: a source the relay ended for
// good keeps the error it ended with, which only its own start() would
// clear, and it has ended.
#[tokio::test]
async fn a_stop_after_the_community_was_deleted_keeps_its_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(deleted_community(listener));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
        config.announce_presence = false;
    });
    let (heard, mut hearing) = mpsc::unbounded_channel();
    relay.listened(Box::new(move |status, _| {
        let _sent = heard.send(status);
    }));
    let _events = relay.start().unwrap();
    while hearing.recv().await.unwrap() != RelayStatus::Error {}
    relay.stop().await;
    assert_eq!(relay.status(), RelayStatus::Stopped);
    let error = relay.error();
    assert_eq!(error.as_deref(), Some("community deleted (close 1008)"));
}

/// A relay that authenticates the agent, then reads nothing more: it
/// answers no ping. What it read once the agent gave up on it.
async fn silent_relay(listener: TcpListener) -> Vec<Message> {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let challenge = json!(["AUTH", "challenge"]).to_string();
    socket.send(Message::text(challenge)).await.unwrap();
    let Some(Ok(Message::Text(auth))) = socket.next().await else {
        panic!("no AUTH");
    };
    let auth: Value = serde_json::from_str(auth.as_str()).unwrap();
    let ok = json!(["OK", auth[1]["id"], true, ""]).to_string();
    socket.send(Message::text(ok)).await.unwrap();
    // Silent until the agent closed: what it sent is read afterwards.
    tokio::time::sleep(Duration::from_secs(60)).await;
    let mut read = Vec::new();
    while let Some(Ok(message)) = socket.next().await {
        read.push(message);
    }
    read
}

// websockets pings every 20 seconds and closes with 1011 once a ping has
// had no pong for 20 more: the source then connects again.
#[tokio::test(start_paused = true)]
async fn a_relay_that_answers_no_ping_is_left() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let relay_read = tokio::spawn(silent_relay(listener));
    let (backed_off, mut backoffs) = mpsc::unbounded_channel();
    let pace = Pace {
        backoff: Arc::new(move |_| -> Waiting {
            let _sent = backed_off.send(());
            Box::pin(std::future::pending())
        }),
        ..Pace::default()
    };
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
        config.announce_presence = false;
    })
    .paced(pace);
    let _events = relay.start().unwrap();
    let left = tokio::time::timeout(Duration::from_secs(300), backoffs.recv()).await;
    assert!(left.is_ok(), "the source never left the relay");
    let read = relay_read.await.unwrap();
    assert!(
        read.iter()
            .any(|message| matches!(message, Message::Ping(_))),
        "{read:?}"
    );
    let closed = read.iter().find_map(|message| {
        let Message::Close(Some(frame)) = message else {
            return None;
        };
        Some(u16::from(frame.code))
    });
    assert_eq!(closed, Some(1011), "{read:?}");
    relay.stop().await;
}

/// A case of the inbound fixture, by its name.
fn inbound_case(name: &str) -> Value {
    let fixture = include_str!("../tests/fixtures/python_buzz_inbound_cases.json");
    let fixture: Value = serde_json::from_str(fixture).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    cases
        .iter()
        .find(|case| case["name"] == name)
        .unwrap()
        .clone()
}

/// The events a case's relay sends on its first connection, once settled.
fn live_of(case: &Value) -> Vec<Value> {
    case["request"]["attempts"][0]["live"]
        .as_array()
        .unwrap()
        .clone()
}

/// A relay that authenticates the agent, accepts each event it publishes,
/// and answers its REQ with `events`, then EOSE, until the agent leaves.
async fn serving_relay(listener: TcpListener, events: Vec<Value>) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let challenge = json!(["AUTH", "challenge"]).to_string();
    socket.send(Message::text(challenge)).await.unwrap();
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let frame: Value = serde_json::from_str(text.as_str()).unwrap();
        let mut answers = Vec::new();
        match frame[0].as_str() {
            Some("AUTH" | "EVENT") => answers.push(json!(["OK", frame[1]["id"], true, ""])),
            Some("REQ") => {
                let sent = events.iter().map(|event| json!(["EVENT", frame[1], event]));
                answers.extend(sent);
                answers.push(json!(["EOSE", frame[1]]));
            }
            _ => {}
        }
        for answer in answers {
            drop(socket.send(Message::text(answer.to_string())).await);
        }
    }
}

/// A clock and waits that never connect again: the backoff waits for
/// ever.
fn never_again(now: i64) -> Pace {
    Pace {
        now: Arc::new(move || now),
        backoff: Arc::new(|_| -> Waiting { Box::pin(std::future::pending()) }),
        ..Pace::default()
    }
}

fn status(status: RelayStatus, error: Option<&str>) -> BuzzEvent {
    let error = error.map(str::to_owned);
    BuzzEvent::Status { status, error }
}

// A binding's host reads with its own parser and awaits each event, as
// Python's source awaits its parser and its emit: the next event waits
// for its turn, and a failure the host reports fails the connection, in
// error, as Python's raising parser does. Each status comes in its order
// among the events.
#[tokio::test]
async fn a_host_reads_in_turns_with_its_own_parser_and_hears_each_status() {
    let live = live_of(&inbound_case("the_same_message_twice"));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serving_relay(listener, live.clone()));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
        config.announce_presence = false;
    });
    let relay = relay
        .with_own_parser()
        .with_statuses()
        .with_host_turns()
        .paced(never_again(0));
    let mut events = relay.start().unwrap();
    let turns = events.turns().unwrap();
    assert_eq!(
        events.recv().await,
        Some(status(RelayStatus::Connecting, None))
    );
    assert_eq!(
        events.recv().await,
        Some(status(RelayStatus::Connected, None))
    );
    let Some(BuzzEvent::Unparsed { event, own_pubkey }) = events.recv().await else {
        panic!("the event is not handed on unparsed");
    };
    assert_eq!(event["id"], live[0]["id"]);
    assert_eq!(own_pubkey, relay.pubkey());
    turns.handled(Some("the host's parser failed".to_owned()));
    let failed = status(RelayStatus::Error, Some("the host's parser failed"));
    assert_eq!(events.recv().await, Some(failed));
    assert_eq!(
        events.recv().await,
        Some(status(RelayStatus::Reconnecting, None))
    );
    assert_eq!(relay.messages_received(), 0);
    relay.stop().await;
    assert_eq!(events.recv().await, None, "the second event was handed on");
}

/// A relay that authenticates the agent, then closes normally as the
/// agent's join comes, unanswered.
async fn closing_at_the_join(listener: TcpListener) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let challenge = json!(["AUTH", "challenge"]).to_string();
    socket.send(Message::text(challenge)).await.unwrap();
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let frame: Value = serde_json::from_str(text.as_str()).unwrap();
        if frame[0] == "AUTH" {
            let ok = json!(["OK", frame[1]["id"], true, ""]).to_string();
            socket.send(Message::text(ok)).await.unwrap();
        } else if frame[1]["kind"] == 9000 {
            let close = CloseFrame {
                code: CloseCode::Normal,
                reason: "".into(),
            };
            drop(socket.close(Some(close)).await);
            return;
        }
    }
}

// buzzkit fails a publication whose connection closed before its answer
// in its words, the close's code among them: what Python's source logs of
// its join.
#[tokio::test]
async fn a_join_cut_by_a_close_is_logged_in_buzzkit_s_words() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(closing_at_the_join(listener));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.announce_presence = false;
    });
    let relay = relay.with_logs().paced(never_again(0));
    let mut events = relay.start().unwrap();
    let error = "connection closed before the relay answered (code 1000)".to_owned();
    let failed = BuzzLog::AutoJoinFailed { error };
    assert_eq!(events.recv().await, Some(BuzzEvent::Logged(failed)));
    relay.stop().await;
}

// A binding that logs Python's lines is handed each, in its order among
// the events: the owner's commands armed as the source starts, then the
// owner's command before it is handed on.
#[tokio::test]
async fn a_binding_is_handed_the_lines_python_logs() {
    let case = inbound_case("a_shutdown_from_the_owner_named_by_owner_pubkey");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serving_relay(listener, live_of(&case)));
    let mut config = case["config"].clone();
    config["relay_url"] = Value::from(format!("ws://127.0.0.1:{port}"));
    config["announce_presence"] = Value::from(false);
    config["auto_join"] = Value::from(false);
    let channel = ChannelId::new("buzz").unwrap();
    let relay = BuzzRelay::new(BuzzConfig::read(&config), channel, RELAY_CHANNEL).unwrap();
    let relay = relay.with_logs().paced(never_again(1_767_225_600));
    relay.set_owner_commands(true);
    let mut events = relay.start().unwrap();
    let owner = "20378734".to_owned();
    let armed = BuzzLog::OwnerCommandsArmed {
        owner: owner.clone(),
    };
    assert_eq!(events.recv().await, Some(BuzzEvent::Logged(armed)));
    let command = "shutdown".to_owned();
    let said = BuzzLog::OwnerCommand { command, owner };
    assert_eq!(events.recv().await, Some(BuzzEvent::Logged(said)));
    let Some(BuzzEvent::OwnerCommand { command, .. }) = events.recv().await else {
        panic!("the command is not handed on");
    };
    assert_eq!(command, "shutdown");
    relay.stop().await;
}

// Python's `on_owner_command` may be set once the source is built: the
// owner's `!shutdown` is then handed on, and the source goes on.
#[tokio::test]
async fn the_owner_s_commands_are_handed_on_once_the_host_asks_for_them() {
    let case = inbound_case("a_shutdown_handed_to_the_callback");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serving_relay(listener, live_of(&case)));
    let mut config = case["config"].clone();
    config["relay_url"] = Value::from(format!("ws://127.0.0.1:{port}"));
    config["announce_presence"] = Value::from(false);
    let channel = ChannelId::new("buzz").unwrap();
    let relay = BuzzRelay::new(BuzzConfig::read(&config), channel, RELAY_CHANNEL).unwrap();
    let relay = relay.paced(never_again(1_767_225_600));
    relay.set_owner_commands(true);
    let mut events = relay.start().unwrap();
    let Some(BuzzEvent::OwnerCommand { command, .. }) = events.recv().await else {
        panic!("the command is not handed on");
    };
    assert_eq!(command, "shutdown");
    assert_eq!(relay.status(), RelayStatus::Connected);
    relay.stop().await;
}
