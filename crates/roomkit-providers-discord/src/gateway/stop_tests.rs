//! A stop of the gateway, as RoomKit's: at once, a close of code 4000 sent
//! where a connection is open, and the connection ended without waiting for
//! Discord's answer; nothing handed on once it was asked, and no connection
//! left behind.

use std::time::{Duration, Instant};

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::discord::{Close, GatewayFake, Session};
use roomkit_providers_client::harness::sms::webhook::{Check, Checks};

use super::BURST_READY_WAIT;
use crate::{DiscordConfig, DiscordEvents, DiscordGateway, GatewayStatus};

const INBOUND: &str = include_str!("../../tests/fixtures/python_discord_inbound_cases.json");

/// Far under the 5 s a stop waited for Discord's answer to its close.
const AT_ONCE: Duration = Duration::from_secs(1);

/// discord.py's `guild_ready_timeout`, by default: a stop asked once READY
/// came is asked while the gateway waits for its guilds.
const GUILD_READY_TIMEOUT: Duration = Duration::from_secs(2);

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

// A stop on an open connection does as RoomKit's (discord.py's close on
// aiohttp, its reader waiting): it sends a close of code 4000 and ends the
// connection without waiting for Discord to answer, while the gateway
// waits for its guilds and once it is connected. No new connection is
// made. The clock is stopped while the stop runs: it takes none of it.
#[tokio::test]
async fn a_stop_on_a_connection_ends_it_without_waiting_for_discord() {
    let checks = Checks::read(INBOUND);
    let case = inbound(&checks);
    for connected in [true, false] {
        let when = if connected {
            "connected"
        } else {
            "waiting for its guilds"
        };
        let fake = fake_of(case);
        let mut gateway = gateway_of(case, &fake);
        if !connected {
            gateway = gateway.with_guild_ready_timeout(GUILD_READY_TIMEOUT);
        }
        let mut events = gateway.start().unwrap();
        if connected {
            assert!(gateway.wait_until_connected().await);
        } else {
            // Every frame read, the barrier's acknowledgement unsent: no
            // frame comes after the close.
            fake.identified().await;
            fake.hold_acks();
            let read = serde_json::json!({"op": 0, "s": 1000, "t": "TYPING_START", "d": {}});
            fake.dispatched(read).await;
            assert_eq!(gateway.status(), GatewayStatus::Connecting, "{when}");
        }
        fake.hold_echoes();
        tokio::time::pause();
        let asked = tokio::time::Instant::now();
        // Bounded: a stop that waited for the held echo again would hang the
        // test instead of failing it.
        let stopped = tokio::time::timeout(AT_ONCE, gateway.stop()).await;
        let took = asked.elapsed();
        tokio::time::resume();
        assert!(
            stopped.is_ok() && took < AT_ONCE,
            "a stop {when} took {took:?} of the clock"
        );
        fake.closed().await;
        let seen = fake.seen();
        let close = Close {
            code: 4000,
            reason: String::new(),
        };
        assert_eq!(seen.closes, [close], "{when}");
        assert_eq!(seen.targets.len(), 1, "{when}: a connection made again");
        let ended = tokio::time::timeout(AT_ONCE, events.recv()).await;
        assert!(
            ended.is_ok_and(|event| event.is_none()),
            "{when}: the connection outlived its stop"
        );
        assert_eq!(gateway.status(), GatewayStatus::Stopped, "{when}");
    }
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

// A stop cut once asked leaves no connection behind: the connection's
// task, which holds its socket, ends, and with it the gateway's events.
#[tokio::test]
async fn a_stop_cut_leaves_no_connection() {
    let checks = Checks::read(INBOUND);
    let case = inbound(&checks);
    let fake = fake_of(case);
    let (gateway, mut events) = connected(case, &fake).await;
    {
        let stopping = gateway.stop();
        tokio::pin!(stopping);
        // One poll asks the stop; the stop is cut there.
        tokio::select! {
            biased;
            () = &mut stopping => {}
            () = std::future::ready(()) => {}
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
