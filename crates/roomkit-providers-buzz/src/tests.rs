//! The behaviours the recorded cases do not hold: a provider over a
//! source gone, a source dropped once started, a bridge nothing listens
//! on, a relay that stops answering pings, a source started twice; and
//! in `waits`, the waits websockets and buzzkit bound.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use roomkit::providers::buzz::BuzzRelayProvider as _;
use roomkit_core::model::{
    ChannelId, ChannelType, EventContent, EventSource, RoomEvent, RoomId, TextContent,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::relay::pace::{Pace, Waiting};
use crate::replay::RELAY_CHANNEL;
use crate::{Buzz, BuzzConfig, BuzzRelay, RelayStatus};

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

// The replay serves a refusal as a connection lost: a bridge nothing
// listens on is refused in httpx's words.
#[tokio::test]
async fn a_bridge_nothing_listens_on_is_refused_in_httpx_words() {
    let relay = relay_at(&format!("ws://127.0.0.1:{}", closed_port().await), |_| {});
    let sent = Buzz::new(&relay)
        .send(&agent_says("hello"), RELAY_CHANNEL)
        .await
        .unwrap();
    assert!(!sent.success);
    assert_eq!(
        sent.error.as_deref(),
        Some("All connection attempts failed")
    );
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
