//! The RCS provider through a local fake of Telnyx's endpoint, as an
//! integrator calls it: a send that allows no fallback, its result read off
//! Telnyx's answer, and a number's capability.

use roomkit::model::{ChannelId, ChannelType, EventSource, RoomEvent, RoomId, TextContent};
use roomkit::providers::rcs::{RcsProvider, SendOptions};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply};
use serde_json::{Value, json};

use crate::{TelnyxRcs, TelnyxRcsConfig, TelnyxRcsOptions};

/// An answer of 200 whose body is `body`, as JSON.
fn answer(body: &Value) -> Reply {
    Reply::Answer {
        status: 200,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Whole(body.to_string().into_bytes()),
    }
}

/// The provider of the agent `agent`, sending to `fake`.
fn provider(fake: &Fake) -> TelnyxRcs {
    let mut config = TelnyxRcsConfig::new("placeholder-not-a-key", "agent");
    config.api_base_url = format!("http://{}", fake.address);
    TelnyxRcs::new(config, TelnyxRcsOptions::default()).unwrap()
}

// Python's TelnyxRCSProvider.send(event, to, fallback=False): the agent as
// sender, type RCS, and no auto_detect, which Telnyx documents as the
// long-SMS check (RMK-2406); an answer whose data.type is SMS reads as
// carried over SMS, with a fallback.
#[tokio::test]
async fn a_message_is_sent_as_the_agent_and_its_channel_read_back() {
    let data = json!({"data": {"id": "m-1", "type": "SMS"}});
    let fake = Fake::serving(vec![answer(&data)]).await;
    let source = EventSource::new(ChannelId::new("agent").unwrap(), ChannelType::AI);
    let event = RoomEvent::new(
        RoomId::new("room-1").unwrap(),
        source,
        TextContent::new("Hi"),
    );
    let options = SendOptions { fallback: false };
    let result = provider(&fake)
        .send(&event, "+15145559999", options)
        .await
        .unwrap();
    let seen = fake.seen();
    assert_eq!(seen[0].target, "/v2/messages");
    let body: Value = serde_json::from_slice(&seen[0].body).unwrap();
    let sent = json!({"from": "agent", "to": "+15145559999", "type": "RCS", "text": "Hi"});
    assert_eq!(body.to_string(), sent.to_string());
    assert_eq!(result.provider_message_id.as_deref(), Some("m-1"));
    assert_eq!(
        (result.channel_used.as_str(), result.fallback),
        ("sms", true)
    );
}

// Python's check_capability(phone_number): a GET for the agent and the
// number, data.rcs_enabled read as Python's bool(); a refusal answers
// false.
#[tokio::test]
async fn a_number_s_capability_is_asked_for_the_agent() {
    let refused = Reply::Answer {
        status: 404,
        headers: Vec::new(),
        body: Body::Whole(Vec::new()),
    };
    let takes = answer(&json!({"data": {"rcs_enabled": true}}));
    let fake = Fake::serving(vec![takes, refused]).await;
    let provider = provider(&fake);
    assert!(provider.check_capability("+15145559999").await.unwrap());
    assert!(!provider.check_capability("+15145559999").await.unwrap());
    let seen = fake.seen();
    let target = "/v2/messaging/rcs/capabilities/agent/+15145559999";
    assert!(seen.iter().all(|seen| seen.target == target), "{seen:?}");
    assert_eq!(RcsProvider::name(&provider), "TelnyxRCSProvider");
    assert_eq!(provider.sender_id(), "agent");
}
