//! The relay source and the readers held to the inbound cases: each
//! session replayed against a fake relay ([`RelayFake`]) that serves the
//! case's attempts, and what it exchanged and handed on compared with
//! Python's; each reader called on the case's event.
//!
//! A case that names an environment runs with its variables as the
//! source's environment, read at each connection as the source reads the
//! machine's, the fakes' ports in place of their placeholders; its
//! `SSL_CERT_FILE` names the authority the replay makes, which signed the
//! certificate the fake relay serves over TLS. A fake proxy answers each
//! CONNECT as the case says.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use roomkit_core::model::{ChannelId, InboundMessage};
use roomkit_providers_client::harness::buzz::reach::{Ports, proxied, proxy_replies};
use roomkit_providers_client::harness::buzz::relay::RelayFake;
use roomkit_providers_client::harness::buzz::session::{Handled, Script, Unanswered};
use roomkit_providers_client::harness::fake::Fake;
use roomkit_providers_client::harness::sms::webhook::{self, Check, Checks};
use roomkit_providers_client::harness::tls::Authority;
use serde_json::{Value, json};

use super::Checked;
use crate::relay::Shared;
use crate::relay::pace::{Awaited, Pace};
use crate::relay::proxy::Proxy;
use crate::relay::reach::{Reach, max_redirects};
use crate::relay::uri::Target;
use crate::{
    BuzzConfig, BuzzEvent, BuzzEvents, BuzzRelay, default_message_parser,
    huddle_announcement_parser, parse_buzz_reaction,
};

mod over_tls;

const INBOUND: &str = include_str!("../../tests/fixtures/python_buzz_inbound_cases.json");

/// The instant Python's clock was stopped at, the capture's: when each
/// source started, which a command's staleness is judged against.
const CLOCK: i64 = 1_767_225_600;

/// The longest a session may take: one that does not end is a failure.
const PATIENCE: Duration = Duration::from_secs(20);

/// The fixture, every case holding a configuration, as the reader of the
/// cases asks: a reader's case is configured by its request.
pub(super) fn checks() -> Checks {
    let mut fixture: Value = serde_json::from_str(INBOUND).unwrap();
    for case in fixture["cases"].as_array_mut().unwrap() {
        case.as_object_mut()
            .unwrap()
            .entry("config")
            .or_insert(Value::Null);
    }
    Checks::read(&fixture.to_string())
}

/// How each case ends, by name: `stop`, the source stopped from outside
/// once its session settled; `stop at the auth` or `stop at the join`,
/// once it sent its AUTH or its join on its last connection; or `source`,
/// the source stopped itself.
fn endings() -> HashMap<String, String> {
    let fixture: Value = serde_json::from_str(INBOUND).unwrap();
    let cases = fixture["cases"].as_array().unwrap().iter();
    let ends = cases.filter_map(|case| {
        let ends = case["ends"].as_str()?;
        Some((case["name"].as_str()?.to_owned(), ends.to_owned()))
    });
    ends.collect()
}

/// What every case gave, by its call and its name.
pub(super) async fn given(checks: &Checks) -> HashMap<(String, String), Value> {
    let endings = endings();
    let mut given = HashMap::new();
    for check in &checks.cases {
        let gave = match check.call.as_str() {
            "session" | "connection" | "relay_events" | "redirect" | "proxy" => {
                let ending = Ending::of(&endings[&check.name]);
                let replayed = tokio::time::timeout(PATIENCE, session(check, ending)).await;
                replayed.unwrap_or_else(|_| panic!("{}: the session does not end", check.name))
            }
            _ => read(check),
        };
        given.insert((check.call.clone(), check.name.clone()), gave);
    }
    given
}

/// A reader's case: what the reader gave of its event, as the fixture
/// writes Python's.
fn read(check: &Check) -> Value {
    let request = check.request();
    let event = &request["event"];
    let channel = || ChannelId::new(request["channel_id"].as_str().unwrap()).unwrap();
    let own = request["own_pubkey"].as_str();
    let parsed = match check.call.as_str() {
        "parse_uri" => return json!({ "result": uri_form(&request["uri"]) }),
        "parse_proxy" => return json!({ "result": proxy_form(&request["proxy"]) }),
        "parse_buzz_reaction" => return json!({ "result": parse_buzz_reaction(event) }),
        "parse_buzz_event" => {
            let ignore_own = request["ignore_own"].as_bool().unwrap_or(true);
            default_message_parser(channel(), ignore_own)(event, own)
        }
        "huddle_announcement_parser" => {
            let started_after = request["started_after"].as_i64();
            huddle_announcement_parser(channel(), started_after)(event, own)
        }
        call => panic!("{}: an unknown call {call}", check.name),
    };
    match parsed {
        Ok(message) => json!({ "result": message.map(|message| message_form(&message)) }),
        Err(error) => json!({"error": {"rust": error.to_string()}}),
    }
}

/// What the source makes of the relay URL `uri` as the fixture writes
/// websockets' `parse_uri`: what the connection uses, or the words it is
/// refused with.
fn uri_form(uri: &Value) -> Value {
    match Target::read(uri.as_str().unwrap()) {
        Ok(target) => json!({
            "secure": target.secure,
            "host": target.host,
            "port": target.port,
            "resource_name": target.resource,
            "user_info": target.user_info,
        }),
        Err(words) => json!({ "refused": words }),
    }
}

/// What the source makes of `proxy` as the fixture writes websockets'
/// `parse_proxy`.
fn proxy_form(proxy: &Value) -> Value {
    match Proxy::read(proxy.as_str().unwrap()) {
        Ok(proxy) => {
            let (username, password) = proxy.credentials.unzip();
            json!({
                "scheme": proxy.scheme,
                "host": proxy.host,
                "port": proxy.port,
                "username": username,
                "password": password,
            })
        }
        Err(words) => json!({ "refused": words }),
    }
}

/// A message as the fixture writes it: Python's `model_dump(mode="json")`.
fn message_form(message: &InboundMessage) -> Value {
    let handed = webhook::handed(std::slice::from_ref(message));
    handed["handed"][0].clone()
}

/// How a case's source ends.
enum Ending {
    /// Stopped once its session settled.
    Stopped,
    /// Stopped once the client sent this: `"AUTH"`, or an event's kind.
    StoppedAt(Value),
    /// It stopped itself.
    ByItself,
}

impl Ending {
    fn of(ends: &str) -> Self {
        match ends {
            "stop" => Self::Stopped,
            "stop at the auth" => Self::StoppedAt(Value::from("AUTH")),
            "stop at the join" => Self::StoppedAt(Value::from(KIND_JOIN)),
            "source" => Self::ByItself,
            ends => panic!("a case that ends otherwise: {ends}"),
        }
    }
}

/// The kind of the event a source joins its channel with.
const KIND_JOIN: u64 = 9000;

/// A source's case: its session with a fake relay serving the case's
/// attempts, from its start until it is stopped as its `ending` says, or
/// until it stops itself.
async fn session(check: &Check, ending: Ending) -> Value {
    let request = check.request();
    let attempts = request["attempts"].as_array().unwrap();
    let presence = check.config["announce_presence"] != false;
    // The fake waits on the source's count, which exists once the source,
    // built on the fake's port, does.
    let shared: Arc<OnceLock<Arc<Shared>>> = Arc::new(OnceLock::new());
    let seen = Arc::clone(&shared);
    let handled: Handled = Arc::new(move |count| {
        let shared = Arc::clone(seen.get().unwrap());
        Box::pin(async move { shared.until_handled(count).await })
    });
    let authority = Authority::new();
    let tls = Some(authority.serving(&["127.0.0.1"]));
    let mut fake = RelayFake::serving(attempts, handled, presence, tls).await;
    if matches!(ending, Ending::StoppedAt(_)) {
        fake.script().hold_answers();
    }
    let around = Around::of(check, &fake, &authority).await;
    let relay = source(check, &around.ports, &fake.script()).reached(around.reach(&authority));
    shared.set(relay.shared()).unwrap();
    let statuses = listened(&relay);
    let mut events = relay.start().unwrap();
    match &ending {
        Ending::ByItself => relay.ended().await,
        Ending::Stopped => {
            fake.script().finished(presence).await;
            relay.stop().await;
        }
        Ending::StoppedAt(sent) => {
            fake.script().until_client_sent(sent).await;
            relay.stop().await;
        }
    }
    fake.script().stopped();
    let (emitted, reactions, commands) = handed_on(&mut events);
    let ports = around.ports;
    let written = |error: Option<String>| error.map(|error| ports.written(&error));
    let heard = statuses.lock().unwrap().clone();
    let statuses: Vec<Value> = heard
        .iter()
        .map(|status| json!([status[0], written(status[1].as_str().map(str::to_owned))]))
        .collect();
    let health = json!({
        "status": relay.status(),
        "error": written(relay.error()),
        "messages_received": relay.messages_received(),
    });
    let mut gave = json!({
        "connections": fake.connections::<Checked>().await,
        "waits": fake.script().waits(),
        "statuses": statuses,
        "health": health,
        "emitted": webhook::handed(&emitted)["handed"],
        "events": reactions,
        "owner_commands": commands,
    });
    if let Some(proxies) = &around.proxies {
        let seen = [proxies.0.seen(), proxies.1.seen()].concat();
        gave["proxied"] = proxied(&seen, &ports);
    }
    gave
}

/// What surrounds a case's source: the fakes' ports, its environment with
/// them in place of their placeholders, and the fake proxies, plain and
/// over TLS, where the case names an environment.
struct Around {
    ports: Ports,
    environment: Vec<(String, String)>,
    proxies: Option<(Fake, Fake)>,
}

impl Around {
    async fn of(check: &Check, fake: &RelayFake, authority: &Authority) -> Self {
        let request = check.request();
        let mut ports = fake.ports();
        ports.closed = closed_port().await;
        if request["attempts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["refused"] == true)
        {
            ports.closed = ports.relay;
        }
        let Some(named) = request["environment"].as_object() else {
            return Self {
                ports,
                environment: Vec::new(),
                proxies: None,
            };
        };
        let secure = check.config["relay_url"]
            .as_str()
            .unwrap()
            .starts_with("wss:");
        let port = if secure { ports.tls } else { ports.relay };
        let replies = proxy_replies(&request["proxy"], ([127, 0, 0, 1], port).into());
        let plain = Fake::serving(replies.clone()).await;
        let over_tls = Fake::serving_tls(replies, authority.serving(&["127.0.0.1"])).await;
        ports.proxy = plain.address.port();
        ports.proxy_tls = over_tls.address.port();
        let environment = named.iter().map(|(name, value)| {
            let value = ports.placed(value.as_str().unwrap());
            (
                name.clone(),
                value.replace(AUTHORITY_FILE, "the replay's authority"),
            )
        });
        Self {
            ports,
            environment: environment.collect(),
            proxies: Some((plain, over_tls)),
        }
    }

    /// How the source reaches the relay: through the case's environment,
    /// trusting the replay's authority.
    fn reach(&self, authority: &Authority) -> Reach {
        let environment = self.environment.clone();
        let bound = environment
            .iter()
            .find(|(name, _)| name == "WEBSOCKETS_MAX_REDIRECTS");
        let tls = Arc::new(authority.trusting());
        Reach {
            max_redirects: max_redirects(bound.map(|(_, value)| value.as_str())).unwrap(),
            variables: Arc::new(move || environment.clone()),
            tls: Arc::new(move || {
                let tls = Arc::clone(&tls);
                Box::pin(async move { Ok(tls) })
            }),
        }
    }
}

/// What stands for the file of the capture's authority.
const AUTHORITY_FILE: &str = "<authority file>";

/// A port of 127.0.0.1 nothing listens on.
async fn closed_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Each change of `relay`'s status and its error, as Python's listener
/// hears them.
fn listened(relay: &BuzzRelay) -> Arc<Mutex<Vec<Value>>> {
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&statuses);
    relay.listened(Box::new(move |status, error| {
        heard.lock().unwrap().push(json!([status, error]));
    }));
    statuses
}

/// What a source handed on, in the fixture's forms: the messages it
/// emitted, the reactions and the owner's commands.
fn handed_on(events: &mut BuzzEvents) -> (Vec<InboundMessage>, Vec<Value>, Vec<Value>) {
    let (mut emitted, mut reactions, mut commands) = (Vec::new(), Vec::new(), Vec::new());
    while let Some(event) = events.try_recv() {
        match event {
            BuzzEvent::Message(message) => emitted.push(message),
            BuzzEvent::Reaction(reaction) => reactions.push(json!(reaction)),
            BuzzEvent::OwnerCommand { command, event } => {
                commands.push(json!({"command": command, "event_id": event["id"]}));
            }
        }
    }
    (emitted, reactions, commands)
}

/// The source a case builds, on the fakes' `ports`, its waits the
/// `script`'s and its clock the capture's.
fn source(check: &Check, ports: &Ports, script: &Script) -> BuzzRelay {
    let mut config = check.config.clone();
    let relay_url = ports.placed(config["relay_url"].as_str().unwrap());
    config["relay_url"] = Value::from(relay_url);
    let arguments = &check.request()["source"];
    let channel = ChannelId::new(arguments["channel_id"].as_str().unwrap()).unwrap();
    let relay_channel = arguments["relay_channel_id"].as_str().unwrap();
    let relay = BuzzRelay::new(BuzzConfig::read(&config), channel.clone(), relay_channel);
    let mut relay = relay.unwrap().paced(pace_of(script));
    if let Some(kinds) = arguments["kinds"].as_array() {
        let kinds = kinds
            .iter()
            .map(|kind| u16::try_from(kind.as_u64().unwrap()).unwrap());
        relay = relay.with_kinds(kinds.collect());
    }
    if arguments["parser"] == "huddle_announcement_parser" {
        let started_after = arguments["started_after"].as_i64();
        relay = relay.with_parser(huddle_announcement_parser(channel, started_after));
    }
    // A callback that raises is one that records: a host's failure to
    // read what the source hands on is no concern of the source's.
    if !arguments["on_event"].is_null() {
        relay = relay.with_reactions();
    }
    if !arguments["on_owner_command"].is_null() {
        relay = relay.with_owner_commands();
    }
    relay
}

/// The source's clock, the capture's, and its waits, the script's.
fn pace_of(script: &Script) -> Pace {
    let (backoff, heartbeat, unanswered) = (script.clone(), script.clone(), script.clone());
    let monotonic = script.clone();
    Pace {
        now: Arc::new(|| CLOCK),
        monotonic: Arc::new(move || monotonic.monotonic()),
        backoff: Arc::new(move |seconds| backoff.backoff(seconds)),
        heartbeat: Arc::new(move |seconds| heartbeat.heartbeat(seconds)),
        unanswered: Arc::new(move |awaited, seconds| {
            let awaited = match awaited {
                Awaited::Auth => Unanswered::Auth,
                Awaited::Event(id) => Unanswered::Event(id),
            };
            unanswered.unanswered(awaited, seconds)
        }),
    }
}

/// Why a proxy refused is worded without its user information.
const NO_CREDENTIALS: &str = "websockets repeats a proxy it refuses in its words, its user \
     information among them, a password too; the source's error, which a host may log or show, \
     leaves the user information out, as the HTTP client's refusals leave out every variable.";

/// Why a connection whose reader failed is closed: Python leaves it open.
const LEFT_OPEN: &str = "buzzkit's reader fails on the frame, and its close() raises the \
     reader's error before it closes the socket, which stays open while the source connects \
     again: a possible defect the capture questions. The crate closes it normally.";

/// Why a stop during the AUTH says no status: Python reports an error.
const STOPPED_IN_ERROR: &str = "Python's connect() fails once the stop closed its socket, and \
     start() reports that as the error 'connection closed before NIP-42 auth completed (code \
     None)', then stopped, which its listener hears: a possible defect the capture questions. \
     The crate says the same goodbye on the wire, and no status after a stop.";

/// Why a stop during the join drops its wait: Python waits on.
const STOPPED_AT_THE_JOIN: &str = "Python's join waits for its answer after the stop (20 s), \
     then start() subscribes on the closed client and reports 'call connect() before \
     subscribe()', then stopped: a possible defect the capture questions. The crate drops the \
     join's wait and says no status after a stop, its goodbye on the wire as Python's.";

/// The inbound cases the crate gives otherwise than Python.
const NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[
        ("a_frame_that_is_an_object", LEFT_OPEN, &["connections is"]),
        ("a_frame_that_is_a_number", LEFT_OPEN, &["connections is"]),
        (
            "an_event_frame_without_its_subscription",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "an_event_frame_without_its_event",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "an_ok_frame_without_its_event",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "an_end_of_stored_events_without_its_subscription",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "a_closed_frame_without_its_subscription",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "a_garbled_frame_in_place_of_the_auth_s_ok",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "an_ok_frame_without_its_event_in_place_of_the_auth_s_ok",
            LEFT_OPEN,
            &["connections is"],
        ),
        (
            "a_challenge_that_is_no_text",
            LEFT_OPEN,
            &["connections is"],
        ),
        ("a_stop_during_the_auth", STOPPED_IN_ERROR, &["statuses is"]),
        (
            "a_stop_during_the_auth_that_leaves_on_stop",
            STOPPED_IN_ERROR,
            &["statuses is"],
        ),
        (
            "a_stop_during_the_auth_without_presence",
            STOPPED_IN_ERROR,
            &["statuses is"],
        ),
        (
            "a_stop_during_the_join",
            STOPPED_AT_THE_JOIN,
            &["waits is", "statuses is"],
        ),
    ],
    by_its_own_rule: &[
        (
            "a_proxy_with_a_user_and_no_password",
            NO_CREDENTIALS,
            &["statuses is"],
        ),
        (
            "a_proxy_with_credentials_and_a_path",
            NO_CREDENTIALS,
            &["statuses is"],
        ),
    ],
    not_ported: &[],
};

#[tokio::test]
async fn every_session_and_every_reading_is_as_python() {
    let checks = checks();
    NAMED.set_apart(&checks);
    let given = given(&checks).await;
    let found = |check: &Check| {
        given
            .get(&(check.call.clone(), check.name.clone()))
            .cloned()
    };
    let (as_python, named) = webhook::replayed_or_named(&checks, &NAMED, found);
    assert_eq!((as_python, named), (192, 16));
}

/// Sessions that are not Python's: a frame less, an event of the client
/// that does not check, a wait less, another status, another message,
/// another count.
const SESSION: [webhook::Wrong; 6] = [
    ("a frame less", "connections", |v| {
        v["connections"][0]["frames"].as_array_mut().unwrap().pop();
    }),
    ("an event that does not check", "connections", |v| {
        v["connections"][0]["frames"][1]["client"][1]["id"] = Value::from("00".repeat(32));
    }),
    ("a wait less", "waits", |v| {
        v["waits"].as_array_mut().unwrap().pop();
    }),
    ("another status", "statuses", |v| {
        v["statuses"][1][0] = Value::from("error");
    }),
    ("another message", "emitted", |v| {
        v["emitted"][0]["content"]["body"] = Value::from("another");
    }),
    ("another count", "health", |v| {
        v["health"]["messages_received"] = Value::from(2);
    }),
];

/// A relay reached otherwise: another `Host`, another redirect, a CONNECT
/// less, another target.
const REACHED: [webhook::Wrong; 4] = [
    ("another host", "connections", |v| {
        v["connections"][1]["host"] = Value::from("127.0.0.1:<port>");
    }),
    ("another redirect", "connections", |v| {
        let answered = &mut v["connections"][0]["frames"][0]["relay answers the upgrade"];
        answered["status"] = Value::from(307);
    }),
    ("a CONNECT less", "proxied", |v| {
        v["proxied"].as_array_mut().unwrap().pop();
    }),
    ("another target", "proxied", |v| {
        v["proxied"][0]["target"] = Value::from("127.0.0.1:<other port>");
    }),
];

/// A reaction or a command handed on otherwise.
const HANDED: [webhook::Wrong; 2] = [
    ("another reaction", "events", |v| {
        v["events"][0]["action"] = Value::from("add");
    }),
    ("another command", "owner_commands", |v| {
        v["owner_commands"][0]["command"] = Value::from("cancel");
    }),
];

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_is_not_python_s() {
    let checks = checks();
    let given = given(&checks).await;
    let found = |check: &Check| {
        given
            .get(&(check.call.clone(), check.name.clone()))
            .cloned()
    };
    webhook::refuses(
        &checks,
        "a_message_from_the_relay_s_history",
        found,
        &SESSION,
    );
    webhook::refuses(&checks, "a_reaction_removed", found, &HANDED[..1]);
    webhook::refuses(&checks, "a_redirect_to_another_port", found, &REACHED[..2]);
    webhook::refuses(
        &checks,
        "a_proxy_that_refuses_the_connect",
        found,
        &REACHED[2..],
    );
    webhook::refuses(
        &checks,
        "a_rotate_handed_to_the_callback",
        found,
        &HANDED[1..],
    );
}
