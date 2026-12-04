//! The provider in a room, end to end: a Messenger channel built on it
//! delivers a room's message, a text or a picture and its caption, through
//! a local fake of the Send API, as an integrator wires it, and the kit's
//! telemetry reads the send's measure (`roomkit.delivery.send_ms`) under
//! Python's name.

use std::sync::Arc;

use roomkit::model::{
    ChannelId, ChannelType, EventContent, InboundMessage, MediaContent, ProviderResult, RoomId,
    TextContent,
};
use roomkit::providers::messenger::MessengerProvider;
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, MessengerChannelOptions, ProcessInboundOptions,
    RoomKit, RoomKitOptions, TransportProvider, messenger_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply, Seen};
use serde_json::{Value, json};

use crate::{FacebookMessenger, MessengerConfig};

/// What a room delivers of `content` through a Messenger channel built on
/// the provider, as an integrator wires it, its Send API a local fake
/// answering `replies`: the requests the fake saw, and the delivery's
/// result.
async fn delivered(
    content: EventContent,
    replies: Vec<Reply>,
    telemetry: &Arc<MockTelemetryProvider>,
) -> (Vec<Seen>, Option<ProviderResult>) {
    let fake = Fake::serving(replies).await;
    let mut config = MessengerConfig::new("placeholder-not-a-key");
    config.api_base_url = format!("http://{}", fake.address);
    let provider = FacebookMessenger::new(config).unwrap();
    assert_eq!(
        MessengerProvider::name(&provider),
        "FacebookMessengerProvider"
    );
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: Some(Arc::clone(telemetry).into()),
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
    let message = InboundMessage::new(ws, "u1", content);
    let inbound = ProcessInboundOptions {
        room_id: Some(room),
        ..ProcessInboundOptions::default()
    };
    let result = kit.process_inbound(message, inbound).await.unwrap();
    kit.close().await.unwrap();
    let answered = result.delivery_results[&messenger].provider_result.clone();
    (fake.seen(), answered)
}

/// The Send API's answer to a message it takes, of id `id`.
fn taken(id: &str) -> Reply {
    let taken = json!({"recipient_id": "psid-1", "message_id": id}).to_string();
    Reply::Answer {
        status: 200,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Whole(taken.into_bytes()),
    }
}

/// The `message` of each JSON request `seen`.
fn messages(seen: &[Seen]) -> Vec<Value> {
    let body = |seen: &Seen| serde_json::from_slice::<Value>(&seen.body).unwrap();
    seen.iter()
        .map(|seen| body(seen)["message"].clone())
        .collect()
}

// Python's FacebookMessengerProvider in a MessengerChannel: the message is
// the Send API's JSON to the binding's facebook_user_id, with the page's
// token as a bearer; send_ms is written under FacebookMessengerProvider,
// and the delivery's result names the message's id.
#[tokio::test]
async fn a_room_s_message_is_sent_through_the_send_api_and_measured() {
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let content = TextContent::new("Hello").into();
    let (seen, answered) = delivered(content, vec![taken("m_1")], &telemetry).await;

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
    assert_eq!(
        answered.unwrap().provider_message_id.as_deref(),
        Some("m_1")
    );
}

// Python: tests/test_providers/test_messenger.py::
// test_a_captioned_picture_reaches_messenger_through_the_kit. A picture
// with its caption, which the channel declares it takes, reaches Messenger
// as an attachment and the text after it, where nothing was sent
// (empty_message); the delivery's result names the first message.
#[tokio::test]
async fn a_captioned_picture_reaches_messenger_through_a_room() {
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let picture = "https://cdn.example.com/p/0.jpg";
    let mut media = MediaContent::new(picture, "image/jpeg").unwrap();
    media.caption = Some("Look".to_owned());
    let replies = vec![taken("m_1"), taken("m_2")];
    let (seen, answered) = delivered(media.into(), replies, &telemetry).await;

    let attachment = json!({"attachment": {"type": "image", "payload": {"url": picture}}});
    assert_eq!(messages(&seen), vec![attachment, json!({"text": "Look"})]);
    let answered = answered.unwrap();
    assert!(answered.success);
    assert_eq!(answered.provider_message_id.as_deref(), Some("m_1"));
}
