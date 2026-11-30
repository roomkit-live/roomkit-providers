//! The RCS provider in a room, end to end: an RCS channel built on it
//! delivers a room's message through a local fake of Twilio's endpoint, as
//! an integrator wires it, and the kit's telemetry reads the send's measure
//! (`roomkit.delivery.send_ms`) under Python's name.

use std::sync::Arc;

use roomkit::model::{ChannelId, ChannelType, InboundMessage, RoomId, TextContent};
use roomkit::providers::rcs::RcsProvider;
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, ProcessInboundOptions, RcsChannelOptions, RoomKit,
    RoomKitOptions, TransportProvider, rcs_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply};
use serde_json::{Value, json};

use crate::{TwilioRcs, TwilioRcsConfig};

/// The provider of the account `AC1`, through the messaging service
/// `MG1`, sending to `fake`.
fn provider(fake: &Fake) -> TwilioRcs {
    let mut config = TwilioRcsConfig::new("AC1", "placeholder-not-a-key", "MG1");
    config.api_base_url = format!("http://{}", fake.address);
    TwilioRcs::new(config).unwrap()
}

// Python's TwilioRCSProvider in an RCSChannel built with fallback=False:
// the message is Twilio's form through the messaging service, to the
// binding's number prefixed rcs:, with the account's Basic credentials;
// send_ms is written under TwilioRCSProvider, and the delivery's result
// names the message's sid.
#[tokio::test]
async fn a_room_s_message_is_sent_over_rcs_only_and_measured() {
    let created = r#"{"sid": "SM0001", "status": "queued"}"#;
    let reply = Reply::Answer {
        status: 201,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Whole(created.as_bytes().to_vec()),
    };
    let fake = Fake::serving(vec![reply]).await;
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: Some(Arc::clone(&telemetry).into()),
        ..RoomKitOptions::default()
    });
    let ws = ChannelId::new("ws").unwrap();
    let rcs = ChannelId::new("rcs").unwrap();
    let options = RecordingTransportOptions::default();
    let transport = RecordingTransport::new(ws.clone(), ChannelType::WEBSOCKET, options);
    kit.register_channel(transport).unwrap();
    let channel = RcsChannelOptions {
        provider: Some(TransportProvider::rcs(provider(&fake))),
        fallback: false,
        ..RcsChannelOptions::default()
    };
    kit.register_channel(rcs_channel(rcs.clone(), channel))
        .unwrap();
    let room = RoomId::new("room-1").unwrap();
    let create = CreateRoomOptions {
        room_id: Some(room.clone()),
        ..CreateRoomOptions::default()
    };
    kit.create_room(create).await.unwrap();
    kit.attach_channel(&room, &ws, AttachChannelOptions::default())
        .await
        .unwrap();
    let attach = AttachChannelOptions {
        metadata: serde_json::from_value(json!({"phone_number": "+15145559999"})).unwrap(),
        ..AttachChannelOptions::default()
    };
    kit.attach_channel(&room, &rcs, attach).await.unwrap();
    let message = InboundMessage::new(ws, "u1", TextContent::new("Hello"));
    let inbound = ProcessInboundOptions {
        room_id: Some(room),
        ..ProcessInboundOptions::default()
    };
    let result = kit.process_inbound(message, inbound).await.unwrap();
    kit.close().await.unwrap();

    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].target, "/2010-04-01/Accounts/AC1/Messages.json");
    let credentials = seen[0].basic("authorization");
    assert_eq!(credentials.as_deref(), Some("AC1:placeholder-not-a-key"));
    let form: Vec<(String, String)> = url::form_urlencoded::parse(&seen[0].body)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let sent = [
        ("MessagingServiceSid", "MG1"),
        ("To", "rcs:+15145559999"),
        ("Body", "Hello"),
    ];
    let sent = sent.map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(form, sent.to_vec());
    let measures: Vec<(String, Value)> = telemetry
        .metrics()
        .into_iter()
        .filter(|(name, ..)| name == "roomkit.delivery.send_ms")
        .map(|(name, _, _, attributes)| (name, attributes["provider"].clone()))
        .collect();
    let named = (
        "roomkit.delivery.send_ms".to_owned(),
        json!("TwilioRCSProvider"),
    );
    assert_eq!(measures, vec![named]);
    let delivered = &result.delivery_results[&rcs];
    let answered = delivered.provider_result.as_ref().unwrap();
    assert_eq!(answered.provider_message_id.as_deref(), Some("SM0001"));
}

// Python's name, the name of its class, and its sender_id, the messaging
// service; the auth token never shows in its Debug.
#[test]
fn the_provider_goes_by_python_s_name_and_sends_through_its_service() {
    let config = TwilioRcsConfig::new("AC1", "placeholder-not-a-key", "MG1");
    let provider = TwilioRcs::new(config).unwrap();
    assert_eq!(RcsProvider::name(&provider), "TwilioRCSProvider");
    assert_eq!(provider.sender_id(), "MG1");
    assert!(provider.supports_fallback());
    assert!(!format!("{provider:?}").contains("placeholder-not-a-key"));
}
