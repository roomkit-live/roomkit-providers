//! A stop of the gateway: at once where no connection is open to send the
//! close on, after the close's echo where one is; nothing handed on once it
//! was asked, and no connection left behind.

use std::time::{Duration, Instant};

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::discord::{self, GatewayFake, Session};
use roomkit_providers_client::harness::sms::webhook::{Check, Checks};

use super::BURST_READY_WAIT;
use crate::{DiscordConfig, DiscordEvents, DiscordGateway, GatewayStatus};

const FIXTURE: &str = include_str!("../../tests/fixtures/python_discord_cases.json");
const INBOUND: &str = include_str!("../../tests/fixtures/python_discord_inbound_cases.json");

/// Far under the 5 s a stop waits for the echo of its close.
const AT_ONCE: Duration = Duration::from_secs(1);

fn gateway_at(url: String) -> DiscordGateway {
    let channel = ChannelId::new("discord").unwrap();
    let mut gateway = DiscordGateway::new(DiscordConfig::new("token"), channel)
        .with_guild_ready_timeout(BURST_READY_WAIT);
    gateway.connect_to(url);
    gateway
}

/// The URL of a loopback port no one listens on: a connection to it is
/// refused.
fn refused() -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    drop(listener);
    url
}

// A stop with no connection open ends at once: one asked before the
// gateway connected, and one while it waits to connect again after a
// refused connection.
#[tokio::test]
async fn a_stop_with_no_connection_ends_at_once() {
    for waited in [Duration::ZERO, Duration::from_millis(100)] {
        let gateway = gateway_at(refused());
        let _events = gateway.start().unwrap();
        tokio::time::sleep(waited).await;
        let asked = Instant::now();
        gateway.stop().await;
        let took = asked.elapsed();
        assert!(
            took < AT_ONCE,
            "a stop {waited:?} after the start took {took:?}"
        );
        assert_eq!(gateway.status(), GatewayStatus::Stopped);
    }
}

// A stop on an open connection sends its close, and returns once the
// close was echoed.
#[tokio::test]
async fn a_stop_on_a_connection_returns_once_its_close_is_echoed() {
    let fixture = discord::read(FIXTURE);
    let made_known = &fixture.case("a_text").config["gateway"];
    let fake = GatewayFake::serving(&Session::of(FIXTURE), made_known);
    let gateway = gateway_at(fake.url());
    let _events = gateway.start().unwrap();
    assert!(gateway.wait_until_connected().await);
    fake.hold_echoes();
    let asked = Instant::now();
    let stopping = gateway.stop();
    tokio::pin!(stopping);
    tokio::select! {
        () = &mut stopping => panic!("the stop returned before the fake took its close"),
        () = fake.closed() => {}
    }
    let early = tokio::time::timeout(Duration::from_millis(50), &mut stopping).await;
    assert!(
        early.is_err(),
        "the stop returned before its close was echoed"
    );
    fake.echo();
    stopping.await;
    assert!(asked.elapsed() < AT_ONCE, "the stop waited past the echo");
    assert_eq!(fake.seen().closes, [1000]);
    assert_eq!(gateway.status(), GatewayStatus::Stopped);
}

/// The inbound case of a message in a guild's channel.
fn inbound(checks: &Checks) -> &Check {
    let named = |check: &&Check| check.name == "a_text_in_a_guild";
    checks.cases.iter().find(named).unwrap()
}

/// A fake that makes `case`'s gateway ready, serving the inbound session.
/// Called within a runtime.
fn fake_of(case: &Check) -> GatewayFake {
    GatewayFake::serving(&Session::of(INBOUND), &case.config["gateway"])
}

/// The gateway of `case`, which connects to `fake`.
fn gateway_of(case: &Check, fake: &GatewayFake) -> DiscordGateway {
    let channel = case.request()["channel_id"].as_str().unwrap();
    let channel = ChannelId::new(channel).unwrap();
    let mut gateway = DiscordGateway::new(DiscordConfig::read(&case.config), channel)
        .with_guild_ready_timeout(BURST_READY_WAIT);
    gateway.connect_to(fake.url());
    gateway
}

/// The gateway of `case` connected to `fake`, and its events.
async fn connected(case: &Check, fake: &GatewayFake) -> (DiscordGateway, DiscordEvents) {
    let gateway = gateway_of(case, fake);
    let events = gateway.start().unwrap();
    assert!(gateway.wait_until_connected().await);
    (gateway, events)
}

// Discord drops the connection after the close, unanswered: twilight
// connects again, and the stop ends there, before the new connection
// identifies or hands on a message.
#[tokio::test]
async fn a_stop_whose_close_is_unanswered_opens_no_new_session() {
    let checks = Checks::read(INBOUND);
    let case = inbound(&checks);
    let fake = fake_of(case);
    let (gateway, mut events) = connected(case, &fake).await;
    fake.drop_on_close();
    let asked = Instant::now();
    let stopping = gateway.stop();
    tokio::pin!(stopping);
    tokio::select! {
        () = &mut stopping => panic!("the stop returned before the fake took its close"),
        () = fake.closed() => {}
    }
    // A message, sent on the next connection right after its HELLO.
    tokio::join!(stopping, fake.written(case.request()["frame"].clone()));
    assert!(
        asked.elapsed() < AT_ONCE,
        "the stop took {:?}",
        asked.elapsed()
    );
    assert_eq!(fake.seen().identifies.len(), 1);
    assert!(
        events.try_recv().is_none(),
        "an event after the stop was asked"
    );
}

// A stop cut while it waits for the echo of its close leaves no
// connection behind: the connection's task, which holds its socket, ends,
// and with it the gateway's events.
#[tokio::test]
async fn a_stop_cut_while_it_waits_leaves_no_connection() {
    let checks = Checks::read(INBOUND);
    let case = inbound(&checks);
    let fake = fake_of(case);
    let (gateway, mut events) = connected(case, &fake).await;
    fake.hold_echoes();
    {
        let stopping = gateway.stop();
        tokio::pin!(stopping);
        tokio::select! {
            () = &mut stopping => panic!("the stop returned before its close was echoed"),
            () = fake.closed() => {}
        }
    }
    let ended = tokio::time::timeout(AT_ONCE, events.recv()).await;
    assert!(
        ended.is_ok_and(|event| event.is_none()),
        "the connection outlived its stop"
    );
}

// A stop asked while a frame is ready to be read is taken before it: the
// frame, read once the close is sent, is not handed on. The gateway runs on
// a runtime the test drives, so that the frame is written and its socket
// marked readable, the connection's task woken but not run, when the stop
// is asked. Told no order, tokio's select reads the frame first in one run
// of three: twenty runs show it.
#[test]
fn a_stop_asked_while_a_frame_is_ready_is_taken_first() {
    let serving = tokio::runtime::Runtime::new().unwrap();
    let driven = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let checks = Checks::read(INBOUND);
    let case = inbound(&checks);
    let fake = {
        let _serving = serving.enter();
        fake_of(case)
    };
    for _ in 0..20 {
        let gateway = gateway_of(case, &fake);
        let mut events = driven.block_on(async {
            let events = gateway.start().unwrap();
            assert!(gateway.wait_until_connected().await);
            events
        });
        serving.block_on(fake.written(case.request()["frame"].clone()));
        // The driven runtime reads its sockets' readiness, which wakes the
        // connection's task, and returns before running it.
        driven.block_on(tokio::task::yield_now());
        driven.block_on(gateway.stop());
        assert!(
            events.try_recv().is_none(),
            "a frame read after the stop handed on"
        );
    }
}
