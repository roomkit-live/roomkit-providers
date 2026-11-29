//! The provider in a room, end to end: an email channel built on it
//! delivers a room's message through a local fake of the vendor's
//! endpoint, as an integrator wires it, and the kit's telemetry reads the
//! send's measure (`roomkit.delivery.send_ms`) where Python writes one.

use std::sync::Arc;

use roomkit::model::{ChannelId, ChannelType, InboundMessage, RoomId, TextContent};
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, EmailChannelOptions, ProcessInboundOptions, RoomKit,
    RoomKitOptions, TransportProvider, email_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply, Seen};
use serde_json::{Value, json};

use crate::{ElasticEmail, ElasticEmailConfig};

/// What a room's message "Hello" to alice@example.com does once the
/// endpoint answers `reply`: the requests the fake saw, and the measures
/// the kit's telemetry read, each `(name, unit, provider)`.
async fn delivered(reply: Reply) -> (Vec<Seen>, Vec<(String, String, Value)>) {
    let fake = Fake::serving(vec![reply]).await;
    let mut config = ElasticEmailConfig::new("placeholder-not-a-key", "desk@example.com");
    config.base_url = format!("http://{}/send", fake.address);
    let provider = ElasticEmail::new(config).unwrap();
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: Some(Arc::clone(&telemetry).into()),
        ..RoomKitOptions::default()
    });
    let ws = ChannelId::new("ws").unwrap();
    let mail = ChannelId::new("mail").unwrap();
    let options = RecordingTransportOptions::default();
    let transport = RecordingTransport::new(ws.clone(), ChannelType::WEBSOCKET, options);
    kit.register_channel(transport).unwrap();
    let channel = EmailChannelOptions {
        provider: Some(TransportProvider::email(provider)),
        from_address: None,
    };
    kit.register_channel(email_channel(mail.clone(), channel))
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
    let recipient = json!({"email_address": "alice@example.com", "subject": "Your order"});
    let attach = AttachChannelOptions {
        metadata: serde_json::from_value(recipient).unwrap(),
        ..AttachChannelOptions::default()
    };
    kit.attach_channel(&room, &mail, attach).await.unwrap();
    let message = InboundMessage::new(ws, "u1", TextContent::new("Hello"));
    let inbound = ProcessInboundOptions {
        room_id: Some(room),
        ..ProcessInboundOptions::default()
    };
    kit.process_inbound(message, inbound).await.unwrap();
    kit.close().await.unwrap();
    let measures = telemetry
        .metrics()
        .into_iter()
        .filter(|(name, ..)| name.starts_with("roomkit.delivery."))
        .map(|(name, _, unit, attributes)| (name, unit, attributes["provider"].clone()))
        .collect();
    (fake.seen(), measures)
}

/// An answer of `status` whose body is `body`, as text.
fn answer(status: u16, content_type: &str, body: &str) -> Reply {
    Reply::Answer {
        status,
        headers: vec![("content-type".to_owned(), content_type.to_owned())],
        body: Body::Whole(body.as_bytes().to_vec()),
    }
}

/// The measures of a delivery the provider's send measured, then the
/// core's measure of the whole delivery.
fn measured() -> Vec<(String, String, Value)> {
    vec![
        (
            "roomkit.delivery.send_ms".to_owned(),
            "ms".to_owned(),
            json!("ElasticEmailProvider"),
        ),
        (
            "roomkit.delivery.duration_ms".to_owned(),
            "ms".to_owned(),
            json!("ElasticEmailProvider"),
        ),
    ]
}

/// The core's measure alone, the provider's send measuring nothing.
fn unmeasured() -> Vec<(String, String, Value)> {
    vec![(
        "roomkit.delivery.duration_ms".to_owned(),
        "ms".to_owned(),
        json!("ElasticEmailProvider"),
    )]
}

// Python's ElasticEmailProvider in an EmailChannel: the message is Elastic
// Email's form, from the configuration's sender, to the binding's
// recipient under the binding's subject; send_ms is written once the
// answer is read as JSON.
#[tokio::test]
async fn a_room_s_message_is_sent_through_elastic_email_and_measured() {
    let sent = r#"{"success": true, "data": {"transactionid": "tx-1"}}"#;
    let (seen, measures) = delivered(answer(200, "application/json", sent)).await;
    assert_eq!(seen.len(), 1);
    let form: Vec<(String, String)> = url::form_urlencoded::parse(&seen[0].body)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let field = |name: &str| {
        form.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(field("to"), Some("alice@example.com"));
    assert_eq!(field("from"), Some("desk@example.com"));
    assert_eq!(field("subject"), Some("Your order"));
    assert_eq!(field("bodyText"), Some("Hello"));
    assert_eq!(measures, measured());
}

// Python writes send_ms after raise_for_status and the answer's JSON: a
// refusal, an answer that is no JSON (whose error ends the delivery before
// the core measures it) and a request that got no answer are not measured.
#[tokio::test]
async fn only_an_answer_of_success_read_as_json_is_measured() {
    let (_, refused) = delivered(answer(401, "application/json", "{}")).await;
    assert_eq!(refused, unmeasured());
    let (_, unread) = delivered(answer(200, "text/plain", "OK")).await;
    assert_eq!(unread, Vec::new());
    let (_, lost) = delivered(Reply::Refused).await;
    assert_eq!(lost, unmeasured());
}
