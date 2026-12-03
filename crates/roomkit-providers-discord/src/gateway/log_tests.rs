//! The lines Python's source logs, handed on by a gateway built with its
//! logs, for a binding to log in Python's words.

use roomkit_core::model::ChannelId;
use roomkit_providers_client::harness::discord::{GatewayFake, Session};
use roomkit_providers_client::harness::sms::webhook::Checks;

use super::BURST_READY_WAIT;
use crate::{DiscordConfig, DiscordEvent, DiscordGateway, DiscordLog};

const INBOUND: &str = include_str!("../../tests/fixtures/python_discord_inbound_cases.json");

// Ready, a gateway built with its logs has handed on the line Python's
// source logs of it: the bot's user and the guilds' names, as the fixture's
// READY and GUILD_CREATE give them. One built without hands nothing of it.
#[tokio::test]
async fn a_gateway_with_its_logs_hands_on_its_ready_line() {
    let checks = Checks::read(INBOUND);
    let case = checks
        .cases
        .iter()
        .find(|check| check.name == "a_text_in_a_guild")
        .unwrap();
    for logs in [true, false] {
        let fake = GatewayFake::serving(&Session::of(INBOUND), &case.config["gateway"]);
        let channel = ChannelId::new("discord").unwrap();
        let mut gateway = DiscordGateway::new(DiscordConfig::new("token"), channel)
            .with_guild_ready_timeout(BURST_READY_WAIT);
        if logs {
            gateway = gateway.with_logs();
        }
        gateway.connect_to(fake.url());
        let mut events = gateway.start().unwrap();
        assert!(gateway.wait_until_connected().await);
        let ready = DiscordLog::Ready {
            user: "roomkit-bot".to_owned(),
            guilds: vec!["RoomKit".to_owned()],
        };
        let expected = logs.then_some(DiscordEvent::Logged(ready));
        assert_eq!(events.try_recv(), expected, "logs: {logs}");
        gateway.stop().await;
    }
}
