//! The provider in a room, end to end: a Messenger channel built on it
//! delivers a room's message through a local fake of the Send API, as an
//! integrator wires it, and the kit's telemetry reads the send's measure
//! (`roomkit.delivery.send_ms`) under Python's name.

use std::sync::Arc;

use roomkit::model::{ChannelId, ChannelType, InboundMessage, RoomId, TextContent};
use roomkit::providers::messenger::MessengerProvider;
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, MessengerChannelOptions, ProcessInboundOptions,
    RoomKit, RoomKitOptions, TransportProvider, messenger_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply};
use serde_json::{Value, json};

use crate::{FacebookMessenger, MessengerConfig};

// Python's FacebookMessengerProvider in a MessengerChannel: the message is
// the Send API's JSON to the binding's facebook_user_id, with the page's
// token as a bearer; send_ms is written under FacebookMessengerProvider,
// and the delivery's result names the message's id.
#[tokio::test]
async fn a_room_s_message_is_sent_through_the_send_api_and_measured() {
    let taken = json!({"recipient_id": "psid-1", "message_id": "m_1"}).to_string();
    let reply = Reply::Answer {
        status: 200,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Whole(taken.into_bytes()),
    };
    let fake = Fake::serving(vec![reply]).await;
    let mut config = MessengerConfig::new("placeholder-not-a-key");
    config.api_base_url = format!("http://{}", fake.address);
    let provider = FacebookMessenger::new(config).unwrap();
    assert_eq!(
        MessengerProvider::name(&provider),
        "FacebookMessengerProvider"
    );
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: Some(Arc::clone(&telemetry).into()),
        ..RoomKitOptions::default()
    });
    let ws = ChannelId::new("ws").unwrap();
    let messenger = ChannelId::new("messenger").unwrap();
    let options = RecordingTransportOptions::default();
    kit.register_channel(RecordingTransport::new(
        ws.clone(),
        ChannelType::WEBSOCKET,
        options,
    ))
    .unwrap();
    let channel = MessengerChannelOptions {
        provider: Some(TransportProvider::messenger(provider)),
    };
    kit.register_channel(messenger_channel(messenger.clone(), channel))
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
        metadata: serde_json::from_value(json!({"facebook_user_id": "psid-1"})).unwrap(),
        ..AttachChannelOptions::default()
    };
    kit.attach_channel(&room, &messenger, attach).await.unwrap();
    let message = InboundMessage::new(ws, "u1", TextContent::new("Hello"));
    let inbound = ProcessInboundOptions {
        room_id: Some(room),
        ..ProcessInboundOptions::default()
    };
    let result = kit.process_inbound(message, inbound).await.unwrap();
    kit.close().await.unwrap();

    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].target, "/v21.0/me/messages");
    assert_eq!(
        seen[0].headers.get("authorization").map(String::as_str),
        Some("Bearer placeholder-not-a-key")
    );
    let body: Value = serde_json::from_slice(&seen[0].body).unwrap();
    let sent = json!({
        "recipient": {"id": "psid-1"}, "messaging_type": "RESPONSE", "message": {"text": "Hello"}
    });
    assert_eq!(body, sent);
    let measures: Vec<Value> = telemetry
        .metrics()
        .into_iter()
        .filter(|(name, ..)| name == "roomkit.delivery.send_ms")
        .map(|(_, _, _, attributes)| attributes["provider"].clone())
        .collect();
    assert_eq!(measures, vec![json!("FacebookMessengerProvider")]);
    let answered = result.delivery_results[&messenger].provider_result.as_ref();
    assert_eq!(
        answered.unwrap().provider_message_id.as_deref(),
        Some("m_1")
    );
}
