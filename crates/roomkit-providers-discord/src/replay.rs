//! The bot and the gateway held to the cases captured on RoomKit's Python
//! `DiscordBotProvider` and `DiscordGatewaySource`
//! (`tests/fixtures/python_discord_cases.json` and
//! `python_discord_inbound_cases.json`, written by
//! `scripts/generate_discord_cases.py`): the same requests sent and the
//! same result given by each method, the same session with the gateway
//! where it is not named, and the same messages and reactions handed on of
//! each dispatch.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use roomkit::ChannelError;
use roomkit::providers::discord::DiscordProvider;
use roomkit_ai::{ProviderError, ProviderErrorOptions};
use roomkit_core::model::ChannelId;
use roomkit_providers_client::Client;
use roomkit_providers_client::harness::discord::{
    self, Asked, BODY_WAIT, Called, Discords, GatewayFake, MEASURES, NONCE,
    NONCE_OF_THE_MESSAGE_TAKEN, NONCE_SENT_AGAIN, RESULT, Session, SessionEntry, dispatched, event,
    held_to, refuses, replayed_or_named, session_differences,
};
use roomkit_providers_client::harness::named::{Does, Entry, Instead, Named, Says};
use roomkit_providers_client::harness::self_test::REQUEST;
use roomkit_providers_client::harness::sms::webhook::{self, Check, Checks};
use roomkit_providers_client::harness::{Replays, let_pass};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::gateway::BURST_READY_WAIT;
use crate::{
    DiscordBot, DiscordConfig, DiscordEvent, DiscordEvents, DiscordGateway, GatewayStatus,
    parse_discord_message,
};

const FIXTURE: &str = include_str!("../tests/fixtures/python_discord_cases.json");

/// Linux's words of a connection reset, which the fixture, captured there,
/// holds.
const LINUX_RESET: &str = "[Errno 104] Connection reset by peer";

/// `fixture`, captured on Linux, with its words of a connection reset as
/// `host` says them: each system numbers a reset its own way (54 on
/// macOS).
fn reset_as_on(fixture: &str, host: &str) -> String {
    fixture.replace(LINUX_RESET, host)
}

/// This host's words of a connection reset, as the bot says them: the
/// number the system names a reset by.
fn host_reset() -> String {
    let reset = (1..=20_000).find(|code| {
        std::io::Error::from_raw_os_error(*code).kind() == std::io::ErrorKind::ConnectionReset
    });
    crate::rest::os_words(reset.expect("the system names a connection reset"))
}
const INBOUND: &str = include_str!("../tests/fixtures/python_discord_inbound_cases.json");

/// The bot of a case, over a gateway connected to a fake that made known
/// what the case's `gateway` says; or over a gateway never started.
struct ReplayedBot {
    bot: DiscordBot,
    gateway: DiscordGateway,
    /// The fake gateway, for a gateway started.
    fake: Option<GatewayFake>,
    /// Whether the fake sends READY.
    ready: bool,
    /// The gateway's events, which no case reads.
    _events: Option<DiscordEvents>,
}

impl Replays for ReplayedBot {
    const KEY_HEADER: &'static str = "authorization";

    fn built(config: &Value) -> Result<Self, ProviderError> {
        let channel = ChannelId::new("discord").expect("a channel id");
        let mut gateway = DiscordGateway::new(DiscordConfig::read(config), channel)
            .with_guild_ready_timeout(BURST_READY_WAIT);
        let made_known = &config["gateway"];
        let (fake, events) = if made_known.is_null() {
            (None, None)
        } else {
            let fake = GatewayFake::serving(&Session::of(FIXTURE), made_known);
            gateway.connect_to(fake.url());
            let events = gateway.start()?;
            (Some(fake), Some(events))
        };
        Ok(Self {
            bot: DiscordBot::new(&gateway)?,
            gateway,
            fake,
            ready: made_known["ready"] == true,
            _events: events,
        })
    }

    fn client(&mut self) -> &mut Client {
        self.bot.client_mut()
    }

    fn point_at(&mut self, fake: SocketAddr) {
        self.bot.point_at(fake);
    }
}

impl ReplayedBot {
    /// Returns once the gateway stands where the case's has it: connected
    /// where the fake sends READY, identified and waiting where it does not.
    async fn settled(&self) {
        let Some(fake) = &self.fake else {
            return;
        };
        fake.identified().await;
        if self.ready {
            assert!(
                self.gateway.wait_until_connected().await,
                "the gateway connects"
            );
        }
    }
}

/// A `ChannelError` as the error a replay compares.
fn provider_error(error: ChannelError) -> ProviderError {
    match error.downcast::<ProviderError>() {
        Ok(error) => *error,
        Err(other) => ProviderError::new(other.to_string(), ProviderErrorOptions::default()),
    }
}

impl Discords for ReplayedBot {
    const KEY: &'static str = "bot_token";

    fn asked<'a>(&'a self, asked: &'a Asked) -> Called<'a> {
        Box::pin(async move {
            self.settled().await;
            match asked {
                Asked::Send {
                    content,
                    to,
                    thread_id,
                } => {
                    let event = event((**content).clone(), thread_id.as_deref());
                    let to = Asked::recipient(to);
                    let sent = DiscordProvider::send(&self.bot, &event, &to).await;
                    let sent = sent.map_err(provider_error)?;
                    Ok(serde_json::to_value(sent).expect("a result is written as JSON"))
                }
                Asked::SendReaction {
                    channel_id,
                    message_id,
                    emoji,
                } => {
                    let reacted = self.bot.send_reaction(channel_id, message_id, emoji).await;
                    reacted.map_err(provider_error)?;
                    Ok(Value::Null)
                }
            }
        })
    }
}

/// Why a reaction Discord refused is an error no provider reproduces.
const RAISED_REFUSAL: &str = "Python's send_reaction raises discord.py's exception, which \
     no provider reproduces. The bot fails with Discord's status and discord.py's words of \
     the refusal.";

/// Why an id that is no Discord id is an error no provider reproduces.
const RAISED_VALUE_ERROR: &str = "Python's send_reaction raises a ValueError of an id that is \
     no Discord id, which no provider reproduces. The bot fails with its words, before any \
     request.";

/// Why a reaction whose answer was cut is an error no provider reproduces.
const RAISED_CUT: &str = "Python's send_reaction raises aiohttp's ClientPayloadError, which \
     no provider reproduces. The bot fails with the shared client's words of a connection \
     that failed, worth another try, and sends no request again, as aiohttp.";

/// Why a refused connection is answered otherwise in the replay.
const REFUSED_AS_LOST: &str = "The fake serves a refused connection as a lost one, the \
     request read and the connection closed, so that the request is kept: the bot reads a \
     server that disconnected, as Python reads the fake's lost connection (the_connection_lost). \
     A connection that cannot be made is said in the client's words, where aiohttp's name the \
     address and the system's reason, which the client does not tell: a difference kept, the \
     maintainer's decision (HITL 1e431160; the crate's test \
     a_send_that_got_no_answer_warns_in_python_s_words).";

/// Why a refused connection of a lookup is answered otherwise in the
/// replay.
const REFUSED_LOOKUP_AS_LOST: &str = "The fake serves a refused connection as a lost one, the \
     request read and the connection closed, so that the request is kept: the bot sends the \
     lookup, a GET, once more, as aiohttp sends again an idempotent request whose connection \
     was lost (the_channel_read_lost), and the fake, past the case's answers, answers it 599. \
     A connection that cannot be made is not sent again, and is said in the client's words: a \
     difference kept, the maintainer's decision (HITL 1e431160; the crate's test \
     a_send_that_got_no_answer_warns_in_python_s_words).";

/// The failure of a refusal Discord answered `status` with.
const fn refusal(requests: usize, status: u16, said: &'static str) -> Instead {
    let does = Does::Fails(Some(status), false, None, Says::Exactly(said));
    Instead { requests, does }
}

/// The `ValueError` of an id that is no Discord id, `said`, before any
/// request.
const fn not_an_id(said: &'static str) -> Instead {
    let does = Does::Fails(None, false, None, Says::Exactly(said));
    Instead { requests: 0, does }
}

/// The failure of a reaction whose answer was cut, after `requests`.
const fn cut(requests: usize) -> Instead {
    let said = "the connection to the provider failed";
    let does = Does::Fails(None, true, None, Says::Exactly(said));
    Instead { requests, does }
}

const ONLY_PYTHON: [Entry; 11] = [
    (
        "a_reaction_s_message_read_cut",
        RAISED_CUT,
        &["a ClientPayloadError no provider reproduces"],
        cut(1),
    ),
    (
        "a_reaction_s_answer_cut",
        RAISED_CUT,
        &["a ClientPayloadError no provider reproduces"],
        cut(2),
    ),
    (
        "a_reaction_to_an_unknown_message",
        RAISED_REFUSAL,
        &["a NotFound no provider reproduces"],
        refusal(1, 404, "404 Not Found (error code: 10008): Unknown Message"),
    ),
    (
        "a_reaction_in_an_unknown_channel",
        RAISED_REFUSAL,
        &["a NotFound no provider reproduces"],
        refusal(1, 404, "404 Not Found (error code: 10003): Unknown Channel"),
    ),
    (
        "a_reaction_of_an_unknown_emoji",
        RAISED_REFUSAL,
        &["a HTTPException no provider reproduces"],
        refusal(2, 400, "400 Bad Request (error code: 10014): Unknown Emoji"),
    ),
    (
        "a_reaction_forbidden",
        RAISED_REFUSAL,
        &["a Forbidden no provider reproduces"],
        refusal(
            2,
            403,
            "403 Forbidden (error code: 50013): Missing Permissions",
        ),
    ),
    (
        "a_reaction_in_a_channel_of_no_id",
        RAISED_VALUE_ERROR,
        &["a ValueError no provider reproduces"],
        not_an_id("not a Discord id: 'general'"),
    ),
    (
        "a_reaction_in_a_channel_of_a_signed_id",
        RAISED_VALUE_ERROR,
        &["a ValueError no provider reproduces"],
        not_an_id("not a Discord id: '+1300000000000000111'"),
    ),
    (
        "a_reaction_to_a_message_of_no_id",
        RAISED_VALUE_ERROR,
        &["a ValueError no provider reproduces"],
        not_an_id("not a Discord id: 'abc'"),
    ),
    (
        "a_reaction_to_a_message_id_past_64_bits",
        RAISED_VALUE_ERROR,
        &["a ValueError no provider reproduces"],
        not_an_id("not a Discord id: '18446744073709551616'"),
    ),
    (
        "a_reaction_of_no_id_with_no_source_started",
        RAISED_VALUE_ERROR,
        &["a ValueError no provider reproduces"],
        not_an_id("not a Discord id: 'general'"),
    ),
];

/// Why a `data:` URI of text is uploaded otherwise than Python.
const TEXT_DATA_URI: &str = "roomkit-rs, at the revision this workspace pins, reads every \
     data: URI's payload as base64, where RoomKit's Python reads one its header does not mark \
     ;base64 as percent-encoded text (RFC 2397). roomkit-rs reads it so since RMK-2407: the \
     bump of the pin to it replays these cases as Python.";

const BY_ITS_OWN_RULE: [Entry; 4] = [
    (
        "the_connection_refused",
        REFUSED_AS_LOST,
        &["the result"],
        Instead {
            requests: 1,
            does: Does::Delivers(false, Some("Server disconnected")),
        },
    ),
    (
        "the_channel_read_refused",
        REFUSED_LOOKUP_AS_LOST,
        &["2 requests sent, where Python sent 1", "the result"],
        Instead {
            requests: 2,
            does: Does::Delivers(false, Some("599  (error code: 0)")),
        },
    ),
    (
        "a_data_uri_of_percent_encoded_text",
        TEXT_DATA_URI,
        &[
            "0 requests sent, where Python sent 1",
            "the measures",
            "the result",
        ],
        Instead {
            requests: 0,
            does: Does::Delivers(false, Some("invalid_media")),
        },
    ),
    (
        "a_data_uri_of_text_that_reads_as_base64",
        TEXT_DATA_URI,
        &["request 0: its body"],
        Instead {
            requests: 1,
            does: Does::Delivers(true, None),
        },
    ),
];

/// The cases answered otherwise than Python.
const NAMED: Named = Named {
    questioned_otherwise: &[],
    only_python: &ONLY_PYTHON,
    by_its_own_rule: &BY_ITS_OWN_RULE,
};

#[tokio::test]
async fn every_call_replays_as_python() {
    let fixture = discord::read(&reset_as_on(FIXTURE, &host_reset()));
    NAMED.set_apart(&fixture);
    let (as_python, named) = replayed_or_named::<ReplayedBot>(&fixture, &NAMED).await;
    assert_eq!((as_python, named), (110, 15));
}

// The fixture's words of a reset, captured on Linux, are replayed in the
// host's, whatever the host.
#[test]
fn a_reset_is_replayed_in_the_host_s_words() {
    let captured = r#"{"error": "[Errno 104] Connection reset by peer", "note": "errno 104"}"#;
    let on_macos = reset_as_on(captured, "[Errno 54] Connection reset by peer");
    let expected = r#"{"error": "[Errno 54] Connection reset by peer", "note": "errno 104"}"#;
    assert_eq!(on_macos, expected);
}

// The replay compares what it says it compares: each wrong refused.
#[tokio::test]
async fn the_replay_refuses_what_is_not_python_s() {
    let fixture = discord::read(FIXTURE);
    refuses::<ReplayedBot>(&fixture, "a_text", &RESULT).await;
    refuses::<ReplayedBot>(&fixture, "a_text", &MEASURES).await;
    refuses::<ReplayedBot>(&fixture, "a_text", &NONCE).await;
    refuses::<ReplayedBot>(&fixture, "a_text", &REQUEST).await;
    let sent_again = "a_server_error_then_sent";
    refuses::<ReplayedBot>(&fixture, sent_again, &NONCE_SENT_AGAIN).await;
    let composite = "a_composite_of_a_text_and_a_picture";
    refuses::<ReplayedBot>(&fixture, composite, &NONCE_OF_THE_MESSAGE_TAKEN).await;
    refuses::<ReplayedBot>(&fixture, "a_rate_limit_then_sent", &BODY_WAIT).await;
}

/// How the session differs from Python's, and why.
const SESSION: [SessionEntry; 6] = [
    (
        "the gateway URL is /?v=10&encoding=json, where Python's is \
         /?v=10&encoding=json&compress=zlib-stream",
        "The gateway asks for no compression of its frames: twilight's zlib and zstd are \
         left out, and Discord sends the same events uncompressed.",
    ),
    (
        "the IDENTIFY's token is \"Bot <config key>\", where Python's is \"<config key>\"",
        "twilight writes the token after the Bot scheme, which Discord takes as discord.py's \
         bare token.",
    ),
    (
        "the IDENTIFY's properties is {\"browser\":\"roomkit-providers\",\
         \"device\":\"roomkit-providers\",\"os\":\"<sys.platform>\"}, where Python's is \
         {\"os\":\"<sys.platform>\",\"browser\":\"discord.py\",\"device\":\"discord.py\"}",
        "The client names itself roomkit-providers, where discord.py names itself; the \
         platform is the system's, as discord.py's is.",
    ),
    (
        "the IDENTIFY's compress is false, where Python's is true",
        "No compression of the payloads is asked for, as none of the frames.",
    ),
    (
        "the IDENTIFY sends capabilities 0, presence null, shard [0,1], which Python's does not",
        "twilight writes these members, each the value Discord takes when it is left out.",
    ),
    (
        "the login: no request, where discord.py sends GET /api/v10/users/@me, \
         GET /api/v10/oauth2/applications/@me",
        "discord.py asks the bot's user and application before it connects; the gateway \
         learns the bot's user from READY, and a token Discord refuses closes the gateway, \
         which then stands in error.",
    ),
];

#[tokio::test]
async fn the_session_is_python_s_where_not_named() {
    let session = Session::of(FIXTURE);
    let fixture = discord::read(FIXTURE);
    let config = &fixture.case("a_text").config;
    let fake = GatewayFake::serving(&session, &config["gateway"]);
    let channel = ChannelId::new("discord").unwrap();
    let mut gateway = DiscordGateway::new(DiscordConfig::read(config), channel);
    gateway.connect_to(fake.url());
    let _events = gateway.start().unwrap();
    let ready = connected_on_the_clock(&fake, &gateway).await;
    gateway.stop().await;
    fake.closed().await;
    let key = config["bot_token"].as_str().unwrap();
    let found = session_differences(&session, &fake.seen(), key, ready);
    held_to(&found, &SESSION);
}

/// When `gateway`, connecting to `fake`, got connected, on the runtime's
/// clock: once it read the frames the fake sent, the clock is stopped and
/// moved on a tenth of a second at a time, so that no test waits for
/// discord.py's 2 seconds, and the moment is known to a tenth.
async fn connected_on_the_clock(fake: &GatewayFake, gateway: &DiscordGateway) -> Instant {
    fake.identified().await;
    let read = json!({"op": 0, "s": 1000, "t": "TYPING_START", "d": {}});
    fake.dispatched(read).await;
    for _ in 0..50 {
        let_pass(Duration::from_millis(100)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        if gateway.status() == GatewayStatus::Connected {
            return Instant::now();
        }
    }
    panic!("the gateway connects within 5 seconds of its clock");
}

/// The dispatches handed on otherwise than Python.
const INBOUND_NAMED: webhook::Named = webhook::Named {
    questioned_otherwise: &[],
    by_its_own_rule: &[],
    not_ported: &[],
};

#[tokio::test]
async fn every_dispatch_is_read_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let given = read_by_the_gateway(&checks, false).await;
    let found = |check: &Check| given.get(&check.name).cloned();
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, found);
    assert_eq!((as_python, named), (26, 0));
}

// A gateway that hands its messages to the host's own parser hands each
// unparsed, the bot's own among them: read by `parse_discord_message`,
// each is the message Python's default parser emits.
#[tokio::test]
async fn every_dispatch_handed_unparsed_reads_as_python() {
    let checks = Checks::read(INBOUND);
    INBOUND_NAMED.set_apart(&checks);
    let given = read_by_the_gateway(&checks, true).await;
    let found = |check: &Check| given.get(&check.name).cloned();
    let (as_python, named) = webhook::replayed_or_named(&checks, &INBOUND_NAMED, found);
    assert_eq!((as_python, named), (26, 0));
}

/// What a gateway handed on of each case's dispatch: the cases of one
/// configuration in order, on one gateway connected to a fake. A gateway
/// of `own_parser` hands its messages unparsed, which are read here as
/// Python's default parser reads them.
async fn read_by_the_gateway(checks: &Checks, own_parser: bool) -> HashMap<String, Value> {
    let session = Session::of(INBOUND);
    let mut configurations: Vec<(&Value, Vec<&Check>)> = Vec::new();
    for check in &checks.cases {
        match configurations
            .iter_mut()
            .find(|(config, _)| **config == check.config)
        {
            Some((_, cases)) => cases.push(check),
            None => configurations.push((&check.config, vec![check])),
        }
    }
    let mut given = HashMap::new();
    for (config, cases) in configurations {
        let fake = GatewayFake::serving(&session, &config["gateway"]);
        let channel = cases[0].request()["channel_id"].as_str().unwrap();
        let channel = ChannelId::new(channel).unwrap();
        let config = DiscordConfig::read(config);
        let ignore_bots = config.ignore_bots;
        let mut gateway =
            DiscordGateway::new(config, channel.clone()).with_guild_ready_timeout(BURST_READY_WAIT);
        if own_parser {
            gateway = gateway.with_own_parser();
        }
        gateway.connect_to(fake.url());
        let mut events = gateway.start().unwrap();
        assert!(gateway.wait_until_connected().await);
        let parser = Parser {
            channel,
            ignore_bots,
            own: own_parser,
        };
        for case in cases {
            fake.dispatched(case.request()["frame"].clone()).await;
            given.insert(case.name.clone(), handed(&mut events, &parser));
        }
        gateway.stop().await;
    }
    given
}

/// How a case's source reads the messages handed unparsed: Python's
/// default parser, on its channel, with its configuration's `ignore_bots`.
struct Parser {
    channel: ChannelId,
    ignore_bots: bool,
    /// Whether the gateway hands its messages unparsed.
    own: bool,
}

/// What the gateway handed on so far, in the fixture's form: a message
/// handed unparsed read by `parser`.
fn handed(events: &mut DiscordEvents, parser: &Parser) -> Value {
    let (mut messages, mut reactions) = (Vec::new(), Vec::new());
    while let Some(event) = events.try_recv() {
        match event {
            DiscordEvent::Message(message) => {
                assert!(!parser.own, "a message parsed, handed to an own parser");
                messages.push(message);
            }
            DiscordEvent::Unparsed {
                message,
                bot_user_id,
            } => {
                assert!(parser.own, "a message unparsed, handed to no own parser");
                let read = parse_discord_message(
                    &message,
                    &parser.channel,
                    bot_user_id.as_deref(),
                    parser.ignore_bots,
                );
                messages.extend(read);
            }
            DiscordEvent::Reaction(reaction) => {
                reactions.push(serde_json::to_value(reaction).unwrap());
            }
            DiscordEvent::Logged(_) => {}
        }
    }
    dispatched(&messages, &reactions)
}
