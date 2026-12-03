//! The waits of a relay source no recorded case holds, each as websockets
//! or buzzkit bounds it, on a paused clock: the opening's 10 seconds, the
//! close's 10, a stop's goodbye, and a stop while the opening waits.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{reading_relay, relay_at, silent_relay};
use crate::RelayStatus;
use crate::relay::pace::{Pace, Waiting};

/// A relay that takes the connection and never answers its upgrade: it
/// says when it took it.
async fn unanswered_upgrade(listener: TcpListener, taken: oneshot::Sender<()>) {
    let (stream, _) = listener.accept().await.unwrap();
    let _taken = taken.send(());
    std::future::pending::<()>().await;
    drop(stream);
}

/// Returns once the source is connected.
async fn connected(relay: &crate::BuzzRelay) {
    while relay.status() != RelayStatus::Connected {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

// websockets' open_timeout: an opening that takes 10 seconds fails.
#[tokio::test(start_paused = true)]
async fn an_upgrade_never_answered_fails_after_10_seconds() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (taken, _) = oneshot::channel();
    tokio::spawn(unanswered_upgrade(listener, taken));
    let (backed_off, mut backoffs) = mpsc::unbounded_channel();
    let pace = Pace {
        backoff: Arc::new(move |_| -> Waiting {
            let _sent = backed_off.send(());
            Box::pin(std::future::pending())
        }),
        ..Pace::default()
    };
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |_| {}).paced(pace);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let hearing = Arc::clone(&heard);
    relay.listened(Box::new(move |status, error| {
        hearing
            .lock()
            .unwrap()
            .push((status, error.map(str::to_owned)));
    }));
    let started = Instant::now();
    let _events = relay.start().unwrap();
    backoffs.recv().await.unwrap();
    assert_eq!(started.elapsed().as_secs(), 10);
    let failed = (
        RelayStatus::Error,
        Some("timed out during opening handshake".to_owned()),
    );
    assert!(heard.lock().unwrap().contains(&failed), "{heard:?}");
    relay.stop().await;
}

// A stop does not wait for an opening under way.
#[tokio::test(start_paused = true)]
async fn a_stop_while_the_upgrade_waits_ends_the_source_at_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (taken, took) = oneshot::channel();
    tokio::spawn(unanswered_upgrade(listener, taken));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |_| {});
    let _events = relay.start().unwrap();
    took.await.unwrap();
    let asked = Instant::now();
    relay.stop().await;
    assert_eq!(asked.elapsed().as_secs(), 0);
}

// websockets' close_timeout: a close the relay never echoes is given up
// after 10 seconds.
#[tokio::test(start_paused = true)]
async fn a_close_never_echoed_is_given_up_after_10_seconds() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(silent_relay(listener));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
        config.announce_presence = false;
    });
    let _events = relay.start().unwrap();
    connected(&relay).await;
    let asked = Instant::now();
    relay.stop().await;
    assert_eq!(asked.elapsed().as_secs(), 10);
}

// A stop says its goodbye whole, each answer awaited as buzzkit awaits it
// (20 s): offline, its leave, then a normal close.
#[tokio::test(start_paused = true)]
async fn a_stop_waits_for_each_answer_of_its_goodbye() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (read, mut frames) = mpsc::unbounded_channel();
    let relay_read = tokio::spawn(reading_relay(listener, read, false));
    let relay = relay_at(&format!("ws://127.0.0.1:{port}"), |config| {
        config.auto_join = false;
        config.leave_on_stop = true;
    });
    let _events = relay.start().unwrap();
    while frames.recv().await.unwrap()[1]["kind"] != 20001 {}
    let asked = Instant::now();
    relay.stop().await;
    assert_eq!(asked.elapsed().as_secs(), 40);
    relay_read.await.unwrap();
    let mut goodbye = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        goodbye.push(frame);
    }
    let said: Vec<Value> = goodbye
        .iter()
        .map(|frame| match frame[0].as_str() {
            Some("EVENT") => frame[1]["kind"].clone(),
            _ => frame.clone(),
        })
        .collect();
    let expected = [
        Value::from(20001),
        Value::from(9022),
        serde_json::json!(["CLOSE", "sub"]),
        serde_json::json!({"close": 1000}),
    ];
    assert_eq!(said, expected, "{goodbye:?}");
}
