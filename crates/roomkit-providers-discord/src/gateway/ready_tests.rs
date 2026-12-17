//! The gateway gets ready as discord.py's client does (its
//! `_delay_ready`): once no guild arrived for `guild_ready_timeout`, 2
//! seconds, after READY or after the last guild that arrived meanwhile; its
//! ready line names every guild that arrived. The clock is stopped and
//! moved on: no test waits for 2 seconds.

use std::time::Duration;

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::discord::{GatewayFake, Session};
use roomkit_providers_client::harness::let_pass;
use roomkit_providers_client::harness::sms::webhook::Checks;
use serde_json::{Value, json};

use crate::{
    DiscordConfig, DiscordEvent, DiscordEvents, DiscordGateway, DiscordLog, GatewayStatus,
};

const INBOUND: &str = include_str!("../../tests/fixtures/python_discord_inbound_cases.json");

/// discord.py's `guild_ready_timeout`, by default.
const GUILD_READY_TIMEOUT: Duration = Duration::from_secs(2);

// Tokio rounds sleep deadlines up to a millisecond. A paused clock can stop
// between the exact deadline and the tick that wakes the gateway.
const TIMER_TICK: Duration = Duration::from_millis(1);

/// How long a test waits for what it expects before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

/// The inbound case whose gateway READY makes one guild known, `RoomKit`.
const IN_A_GUILD: &str = "a_text_in_a_guild";

/// A fake that makes the inbound case `IN_A_GUILD`'s gateway ready, with
/// READY's guilds `guilds` where given, and a gateway connected to it, with
/// its logs, started: its events.
fn started(guilds: Option<&[Value]>) -> (GatewayFake, DiscordGateway, DiscordEvents) {
    let mut fixture: Value = serde_json::from_str(INBOUND).unwrap();
    let checks = Checks::read(INBOUND);
    let case = checks.cases.iter().find(|check| check.name == IN_A_GUILD);
    let mut made_known = case.unwrap().config["gateway"].clone();
    if let Some(guilds) = guilds {
        let frames = fixture["session"]["frames"].as_array_mut().unwrap();
        let ready = frames.iter_mut().find(|frame| frame["t"] == "READY");
        ready.unwrap()["d"]["guilds"] = Value::from(guilds.to_vec());
        made_known["guilds"] = Value::from(guilds.to_vec());
    }
    let session = Session::of(&fixture.to_string());
    let fake = GatewayFake::serving(&session, &made_known);
    let channel = ChannelId::new("discord").unwrap();
    let mut gateway = DiscordGateway::new(DiscordConfig::new("token"), channel).with_logs();
    gateway.connect_to(fake.url());
    let events = gateway.start().unwrap();
    (fake, gateway, events)
}

/// Drain the initial frames before moving the simulated clock. The first
/// heartbeat proves the client read READY. The second proves it received
/// traffic after sending that heartbeat. Otherwise a scheduled heartbeat
/// can run before the first acknowledgement and trigger a reconnect.
async fn read_initial_frames(fake: &GatewayFake) {
    fake.identified().await;
    for sequence in [999, 1000] {
        let typing = json!({"op": 0, "s": sequence, "t": "TYPING_START", "d": {}});
        fake.dispatched(typing).await;
    }
}

/// The gateway's status once the tasks woken so far ran, the clock
/// stopped: what moving it on woke runs within these turns.
async fn status_after_turns(gateway: &DiscordGateway) -> GatewayStatus {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    gateway.status()
}

/// The line the gateway handed on as it got ready.
fn ready_line(events: &mut DiscordEvents) -> DiscordLog {
    loop {
        match events.try_recv() {
            Some(DiscordEvent::Logged(line)) => return line,
            Some(_) => {}
            None => panic!("the gateway handed on no ready line"),
        }
    }
}

/// A `GUILD_CREATE` of the guild `id`, of the sequence `sequence`, with
/// `data`.
fn guild_created(sequence: u64, id: &str, data: &Value) -> Value {
    let mut created = json!({"id": id, "channels": []});
    created
        .as_object_mut()
        .unwrap()
        .extend(data.as_object().unwrap().clone());
    json!({"op": 0, "s": sequence, "t": "GUILD_CREATE", "d": created})
}

// Every guild READY announced arrived, or it announced none: the gateway
// is ready 2 seconds past the last guild, or past READY, as discord.py's
// client, not before.
#[tokio::test]
async fn the_gateway_is_ready_once_no_guild_came_for_2_seconds() {
    for guilds in [None, Some(&[][..])] {
        let (fake, gateway, mut events) = started(guilds);
        read_initial_frames(&fake).await;
        tokio::time::pause();
        let why = format!("READY announcing {guilds:?}");
        assert_eq!(gateway.status(), GatewayStatus::Connecting, "{why}");
        tokio::time::advance(GUILD_READY_TIMEOUT / 2).await;
        assert_eq!(
            status_after_turns(&gateway).await,
            GatewayStatus::Connecting,
            "{why}"
        );
        tokio::time::advance(GUILD_READY_TIMEOUT / 2 + TIMER_TICK).await;
        assert_eq!(
            status_after_turns(&gateway).await,
            GatewayStatus::Connected,
            "{why}"
        );
        tokio::time::resume();
        let named = if guilds.is_some() {
            vec![]
        } else {
            vec!["RoomKit".to_owned()]
        };
        let ready = DiscordLog::Ready {
            user: "roomkit-bot".to_owned(),
            guilds: named,
        };
        assert_eq!(ready_line(&mut events), ready, "{why}");
        tokio::time::timeout(PATIENCE, gateway.stop())
            .await
            .unwrap();
    }
}

// A guild that arrives while the gateway waits makes it wait 2 seconds
// more, and its ready line names it, as discord.py's client waits for it.
#[tokio::test]
async fn a_guild_that_arrives_meanwhile_is_waited_for() {
    let (fake, gateway, mut events) = started(None);
    read_initial_frames(&fake).await;
    let_pass(GUILD_READY_TIMEOUT / 2).await;
    let joined = guild_created(1001, "1300000000000000999", &json!({"name": "Joined"}));
    fake.dispatched(joined).await;
    tokio::time::pause();
    // Past the wait READY's guild began, within the one the new guild began.
    tokio::time::advance(GUILD_READY_TIMEOUT * 3 / 4).await;
    assert_eq!(
        status_after_turns(&gateway).await,
        GatewayStatus::Connecting
    );
    tokio::time::advance(GUILD_READY_TIMEOUT / 2).await;
    assert_eq!(status_after_turns(&gateway).await, GatewayStatus::Connected);
    tokio::time::resume();
    let ready = DiscordLog::Ready {
        user: "roomkit-bot".to_owned(),
        guilds: vec!["RoomKit".to_owned(), "Joined".to_owned()],
    };
    assert_eq!(ready_line(&mut events), ready);
    tokio::time::timeout(PATIENCE, gateway.stop())
        .await
        .unwrap();
}

// A guild that arrives unavailable is no guild arrived: the gateway waits
// no longer for it, as discord.py's client puts none on hold.
#[tokio::test]
async fn a_guild_that_arrives_unavailable_is_not_waited_for() {
    let (fake, gateway, _events) = started(None);
    read_initial_frames(&fake).await;
    let_pass(GUILD_READY_TIMEOUT / 2).await;
    let unavailable = json!({"unavailable": true});
    fake.dispatched(guild_created(1001, "1300000000000000999", &unavailable))
        .await;
    tokio::time::pause();
    tokio::time::advance(GUILD_READY_TIMEOUT * 3 / 4).await;
    assert_eq!(status_after_turns(&gateway).await, GatewayStatus::Connected);
    tokio::time::resume();
    tokio::time::timeout(PATIENCE, gateway.stop())
        .await
        .unwrap();
}

// A guild that arrives once the gateway is ready, a guild the bot joins,
// starts no wait: no second ready line comes, as discord.py's client, its
// wait over, dispatches no other `on_ready` for it.
#[tokio::test]
async fn a_guild_that_arrives_once_ready_brings_no_ready_line() {
    let (fake, gateway, mut events) = started(None);
    read_initial_frames(&fake).await;
    tokio::time::pause();
    tokio::time::advance(GUILD_READY_TIMEOUT + TIMER_TICK).await;
    assert_eq!(status_after_turns(&gateway).await, GatewayStatus::Connected);
    tokio::time::resume();
    ready_line(&mut events);
    let joined = guild_created(1001, "1300000000000000999", &json!({"name": "Joined"}));
    fake.dispatched(joined).await;
    tokio::time::pause();
    tokio::time::advance(GUILD_READY_TIMEOUT * 2).await;
    status_after_turns(&gateway).await;
    tokio::time::resume();
    let mut lines = Vec::new();
    while let Some(event) = events.try_recv() {
        if let DiscordEvent::Logged(line) = event {
            lines.push(line);
        }
    }
    assert_eq!(lines, [], "a ready line for a guild joined once ready");
    tokio::time::timeout(PATIENCE, gateway.stop())
        .await
        .unwrap();
}

// A stop asked while the gateway waits for its guilds ends the wait: no
// ready line comes, even while Discord holds back its answer to the close,
// as RoomKit's source, stopped, logs none.
#[tokio::test]
async fn a_stop_during_the_wait_gives_no_ready_line() {
    let (fake, gateway, mut events) = started(None);
    fake.hold_acks();
    read_initial_frames(&fake).await;
    fake.hold_echoes();
    let stopping = gateway.stop();
    tokio::pin!(stopping);
    let mut stopped = false;
    tokio::select! {
        () = &mut stopping => stopped = true,
        () = fake.closed() => {}
    }
    tokio::time::pause();
    tokio::time::advance(GUILD_READY_TIMEOUT * 2).await;
    status_after_turns(&gateway).await;
    tokio::time::resume();
    fake.echo();
    if !stopped {
        tokio::time::timeout(PATIENCE, stopping).await.unwrap();
    }
    let mut lines = Vec::new();
    while let Some(event) = events.try_recv() {
        if let DiscordEvent::Logged(line) = event {
            lines.push(line);
        }
    }
    assert_eq!(lines, [], "a ready line once the stop was asked");
    assert_eq!(gateway.status(), GatewayStatus::Stopped);
}
