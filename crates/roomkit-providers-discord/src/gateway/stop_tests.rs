//! A stop of the gateway: at once where no connection is open to send the
//! close on, after the close's echo where one is.

use std::time::{Duration, Instant};

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::discord::{self, GatewayFake, Session};

use crate::{DiscordConfig, DiscordGateway, GatewayStatus};

const FIXTURE: &str = include_str!("../../tests/fixtures/python_discord_cases.json");

/// Far under the 5 s a stop waits for the echo of its close.
const AT_ONCE: Duration = Duration::from_secs(1);

fn gateway_at(url: String) -> DiscordGateway {
    let channel = ChannelId::new("discord").unwrap();
    let mut gateway = DiscordGateway::new(DiscordConfig::new("token"), channel);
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
