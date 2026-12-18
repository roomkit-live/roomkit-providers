use roomkit::RoomKitError;
use roomkit::providers::discord::DiscordProvider;
use roomkit_ai::ProviderError;
use roomkit_core::model::{ChannelId, EventContent, TextContent};
use roomkit_providers_client::harness::discord::{self, GatewayFake, Session, event};
use roomkit_providers_client::harness::fake::{Door, Fake, Reply};
use roomkit_providers_client::multipart;
use serde_json::json;

use super::{DiscordBot, FORBIDDEN_IN_HEADER, payload_of};
use crate::payload::{Body, File};
use crate::state::GatewayStatus;
use crate::testing::answer;
use crate::{DiscordConfig, DiscordGateway};

const FIXTURE: &str = include_str!("../../tests/fixtures/python_discord_cases.json");

fn gateway() -> DiscordGateway {
    let channel = ChannelId::new("discord").unwrap();
    DiscordGateway::new(DiscordConfig::new("token"), channel)
        .with_guild_ready_timeout(crate::gateway::BURST_READY_WAIT)
}

fn hello() -> roomkit_core::model::RoomEvent {
    event(EventContent::Text(TextContent::new("hello")), None)
}

/// `gateway` made the text channel `id` known, in a guild READY
/// announced.
fn made_known(gateway: &DiscordGateway, id: &str) {
    let shared = gateway.shared();
    let mut cache = shared.cache();
    cache.ready(&json!({"user": {"id": "1"}, "guilds": [{"id": "100", "unavailable": true}]}));
    let channels = json!([{"id": id, "type": 0, "name": "general"}]);
    cache.guild_created(&json!({"id": "100", "channels": channels}));
}

// A file's name is written as discord.py's form (aiohttp's,
// `quote_fields=False`) writes it: a quote and a backslash escaped with
// a backslash, a tab as is. Any other control character is refused, in
// aiohttp's words, before any request.
#[test]
fn a_file_name_is_written_as_discord_py_writes_it() {
    let payload = |filename: &str| {
        let file = File {
            filename: filename.to_owned(),
            data: b"x".to_vec(),
        };
        let payload_json = "{}".to_owned();
        payload_of(Body::Multipart { payload_json, file })
    };
    for (filename, written) in [
        ("a\"b.png", r#""a\"b.png""#),
        ("a\tb.png", "\"a\tb.png\""),
        ("a\\b.png", r#""a\\b.png""#),
        ("café;%22.png", r#""café;%22.png""#),
    ] {
        let payload = payload(filename).unwrap();
        let (body, content_type) = (payload.body.unwrap(), payload.content_type.unwrap());
        let parts = multipart::parsed(&body, &content_type).unwrap();
        assert_eq!(parts[1].filename.as_deref(), Some(written), "{filename:?}");
    }
    for filename in ["a\u{7f}b.png", "a\u{1b}b.png", "a\r\nb.png", "a\u{0}b.png"] {
        let refused = payload(filename).unwrap_err();
        let value = refused.downcast_ref::<RoomKitError>();
        assert!(
            matches!(value, Some(RoomKitError::Value(said)) if said == FORBIDDEN_IN_HEADER),
            "{filename:?}: {refused:?}"
        );
    }
}

// Python's send reads `data['retry_after']` of a 429 from Discord's
// edge: one that names none raises `KeyError` out of send, which is no
// `DiscordException` the provider answers a result for.
#[tokio::test]
async fn a_429_that_names_no_retry_after_is_an_error_out_of_send() {
    let limited = json!({"message": "You are being rate limited.", "global": false});
    let replies = vec![
        answer(200, &[], &json!({"id": "123", "type": 0})),
        answer(429, &[("via", "1.1 google")], &limited),
    ];
    let fake = Fake::serving(replies).await;
    let gateway = gateway();
    gateway.shared().set_status(GatewayStatus::Connected);
    let mut bot = DiscordBot::new(&gateway).unwrap();
    bot.point_at(fake.address);
    let sent = DiscordProvider::send(&bot, &hello(), "123").await;
    assert!(sent.is_err(), "a result for Python's KeyError: {sent:?}");
    assert_eq!(fake.seen().len(), 2, "the 429 is not tried again");
}

// A send Discord refuses is a failed result in discord.py's words, and
// the warning Python's provider logs of it: of the channel's lookup, or
// of the message's send.
#[tokio::test]
async fn a_refused_send_warns_in_python_s_words() {
    let missing = json!({"message": "Missing Permissions", "code": 50013});
    let invalid = json!({"message": "Invalid Form Body", "code": 50035});
    let cases = [
        (
            vec![
                answer(200, &[], &json!({"id": "123", "type": 0})),
                answer(403, &[], &missing),
            ],
            "Discord send failed: 403 Forbidden (error code: 50013): Missing Permissions",
        ),
        (
            vec![answer(400, &[], &invalid)],
            "Discord channel lookup failed: 400 Bad Request (error code: 50035): \
             Invalid Form Body",
        ),
    ];
    for (replies, warned) in cases {
        let fake = Fake::serving(replies).await;
        let gateway = gateway();
        gateway.shared().set_status(GatewayStatus::Connected);
        let mut bot = DiscordBot::new(&gateway).unwrap();
        bot.point_at(fake.address);
        let (sent, warning) = bot.send_warned(&hello(), "123").await.unwrap();
        let said = warned.split_once(": ").unwrap().1;
        assert_eq!(sent.error.as_deref(), Some(said));
        assert_eq!(warning.as_deref(), Some(warned));
    }
}

// Python's `_failed` declares a refused send retryable by its status,
// the rule every provider shares: a conflict or a timeout Discord
// answered may pass on a retry, as a rate limit or a server error.
#[tokio::test]
async fn a_refused_send_is_declared_retryable_by_its_status() {
    let cases = [
        (408, true),
        (409, true),
        (503, true),
        (403, false),
        (404, false),
    ];
    for (status, retryable) in cases {
        let said = json!({"message": "refused", "code": 0});
        let replies = vec![
            answer(200, &[], &json!({"id": "123", "type": 0})),
            answer(status, &[], &said),
        ];
        let fake = Fake::serving(replies).await;
        let gateway = gateway();
        gateway.shared().set_status(GatewayStatus::Connected);
        let mut bot = DiscordBot::new(&gateway).unwrap();
        bot.point_at(fake.address);
        let sent = DiscordProvider::send(&bot, &hello(), "123").await.unwrap();
        assert_eq!(sent.metadata["retryable"], json!(retryable), "{status}");
    }
}

// A reaction Discord refuses is an error retryable by the same rule.
#[tokio::test]
async fn a_refused_reaction_is_an_error_retryable_by_its_status() {
    for (status, retryable) in [(408, true), (409, true), (403, false)] {
        let said = json!({"message": "refused", "code": 0});
        let fake = Fake::serving(vec![answer(status, &[], &said)]).await;
        let gateway = gateway();
        gateway.shared().set_status(GatewayStatus::Connected);
        let mut bot = DiscordBot::new(&gateway).unwrap();
        bot.point_at(fake.address);
        let raised = bot.send_reaction("123", "456", "👍").await.unwrap_err();
        let error = raised.downcast_ref::<ProviderError>().unwrap();
        assert_eq!(error.retryable, retryable, "{status}");
    }
}

// A send that got no answer is a failed result in aiohttp's words, and
// the warning Python's provider logs of it, of the channel's lookup or
// of the message's send: a connection lost once the request was read
// (the lookup, a GET, sent once more, as aiohttp sends it), and one
// that cannot be made, in the client's words.
#[tokio::test]
async fn a_send_that_got_no_answer_warns_in_python_s_words() {
    let lost = "Server disconnected";
    let unmade = "the connection to the provider failed";
    let door = Door::open().await;
    let nowhere = door.refusing();
    let cases = [
        (vec![Reply::Refused], true, 1, "Discord send failed", lost),
        (
            vec![Reply::Refused; 2],
            false,
            2,
            "Discord channel lookup failed",
            lost,
        ),
        (Vec::new(), true, 0, "Discord send failed", unmade),
        (
            Vec::new(),
            false,
            0,
            "Discord channel lookup failed",
            unmade,
        ),
    ];
    for (replies, known, asked, stage, said) in cases {
        let fake = Fake::serving(replies.clone()).await;
        let gateway = gateway();
        gateway.shared().set_status(GatewayStatus::Connected);
        if known {
            made_known(&gateway, "123");
        }
        let mut bot = DiscordBot::new(&gateway).unwrap();
        bot.point_at(if replies.is_empty() {
            nowhere
        } else {
            fake.address
        });
        let (sent, warning) = bot.send_warned(&hello(), "123").await.unwrap();
        assert_eq!(sent.error.as_deref(), Some(said), "{stage}");
        assert_eq!(warning, Some(format!("{stage}: {said}")));
        assert_eq!(fake.seen().len(), asked, "{stage}: {said}");
    }
}

// A bot built over a gateway that is dropped sends nothing more, as one
// whose gateway is stopped: Python's source closes its client.
#[tokio::test]
async fn a_bot_whose_gateway_is_dropped_sends_nothing() {
    let fixture = discord::read(FIXTURE);
    let made_known = &fixture.case("a_text").config["gateway"];
    let session = GatewayFake::serving(&Session::of(FIXTURE), made_known);
    let mut gateway = gateway();
    gateway.connect_to(session.url());
    let _events = gateway.start().unwrap();
    assert!(gateway.wait_until_connected().await);
    let rest = Fake::serving(Vec::new()).await;
    let mut bot = DiscordBot::new(&gateway).unwrap();
    bot.point_at(rest.address);
    drop(gateway);
    let sent = DiscordProvider::send(&bot, &hello(), "123").await.unwrap();
    assert_eq!(sent.error.as_deref(), Some("discord_not_connected"));
    assert!(
        rest.seen().is_empty(),
        "the bot sent once its gateway was dropped"
    );
}
