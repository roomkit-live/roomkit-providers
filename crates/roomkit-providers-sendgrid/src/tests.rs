//! The provider in a room, end to end: an email channel built on it
//! delivers a room's message through a local fake of the vendor's
//! endpoint, as an integrator wires it, and the kit's telemetry reads the
//! send's measure (`roomkit.delivery.send_ms`) where Python writes one.

use std::sync::Arc;

use roomkit::model::{
    ChannelId, ChannelType, CompositeContent, EventContent, InboundMessage, MediaContent,
    RichContent, RichFormat, RoomId, TextContent,
};
use roomkit::store::ConversationStore as _;
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, EmailChannelOptions, ProcessInboundOptions, RoomKit,
    RoomKitOptions, SendEventOptions, TransportProvider, email_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply, Seen};
use serde_json::{Value, json};

use crate::{SendGrid, SendGridConfig};

/// What a room's message "Hello" to alice@example.com does once the
/// endpoint answers `reply`: the requests the fake saw, and the measures
/// the kit's telemetry read, each `(name, unit, provider)`.
async fn delivered(reply: Reply) -> (Vec<Seen>, Vec<(String, String, Value)>) {
    let fake = Fake::serving(vec![reply]).await;
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let (kit, room, ws) = room_on(&fake, Some(Arc::clone(&telemetry))).await;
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

/// A kit whose room `room-1` holds a websocket channel, `ws`, and an email
/// channel on the provider sending to `fake`, bound to alice@example.com
/// under the subject "Your order"; and the room and the websocket channel.
async fn room_on(
    fake: &Fake,
    telemetry: Option<Arc<MockTelemetryProvider>>,
) -> (RoomKit, RoomId, ChannelId) {
    let mut config = SendGridConfig::new("placeholder-not-a-key", "desk@example.com");
    config.base_url = format!("http://{}/send", fake.address);
    let provider = SendGrid::new(config).unwrap();
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: telemetry.map(Into::into),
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
    (kit, room, ws)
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
            json!("SendGridProvider"),
        ),
        (
            "roomkit.delivery.duration_ms".to_owned(),
            "ms".to_owned(),
            json!("SendGridProvider"),
        ),
    ]
}

/// The core's measure alone, the provider's send measuring nothing.
fn unmeasured() -> Vec<(String, String, Value)> {
    vec![(
        "roomkit.delivery.duration_ms".to_owned(),
        "ms".to_owned(),
        json!("SendGridProvider"),
    )]
}

// Python's SendGridProvider in an EmailChannel: the message is SendGrid's
// JSON, from the configuration's sender, to the binding's recipient under
// the binding's subject; send_ms is written once the answer came.
#[tokio::test]
async fn a_room_s_message_is_sent_through_sendgrid_and_measured() {
    let accepted = Reply::Answer {
        status: 202,
        headers: vec![("x-message-id".to_owned(), "msg-1".to_owned())],
        body: Body::Whole(Vec::new()),
    };
    let (seen, measures) = delivered(accepted).await;
    assert_eq!(seen.len(), 1);
    let mail: Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(
        mail["personalizations"],
        json!([{"to": [{"email": "alice@example.com"}]}])
    );
    assert_eq!(
        (&mail["from"], &mail["subject"]),
        (&json!({"email": "desk@example.com"}), &json!("Your order"))
    );
    assert_eq!(
        mail["content"],
        json!([{"type": "text/plain", "value": "Hello"}])
    );
    assert_eq!(measures, measured());
}

// Python records send_ms before raise_for_status, so a refusal is measured;
// a request that got no answer raises inside the post and is not.
#[tokio::test]
async fn a_refusal_is_measured_and_a_request_that_got_no_answer_is_not() {
    let (_, refused) = delivered(answer(401, "application/json", "{}")).await;
    assert_eq!(refused, measured());
    let (_, lost) = delivered(Reply::Refused).await;
    assert_eq!(lost, unmeasured());
}

// Python's test_a_composite_reaches_sendgrid_through_the_kit (RMK-2415): a
// rich text, a picture given as a data: URI and a document's link reach
// SendGrid as one email, in order, the rich text's plain text its line of
// the plain-text body, the picture attached inline under its cid:.
#[tokio::test]
async fn a_composite_reaches_sendgrid_as_one_email_in_order() {
    let accepted = Reply::Answer {
        status: 202,
        headers: vec![("x-message-id".to_owned(), "msg-1".to_owned())],
        body: Body::Whole(Vec::new()),
    };
    let fake = Fake::serving(vec![accepted]).await;
    let (kit, room, ws) = room_on(&fake, None).await;
    let report = "https://cdn.example.com/report.pdf";
    let mut document = MediaContent::new(report, "application/pdf").unwrap();
    document.filename = Some("report.pdf".to_owned());
    let mut rich = RichContent::new("<p><b>Your receipt</b></p>");
    rich.format = RichFormat::Html;
    rich.plain_text = Some("Your receipt".to_owned());
    let parts: Vec<EventContent> = vec![
        rich.into(),
        MediaContent::new("data:image/png;base64,iVBORw0KGgo=", "image/png")
            .unwrap()
            .into(),
        document.into(),
    ];
    let content = CompositeContent::new(parts).unwrap();
    let sent = kit
        .send_event(&room, &ws, content, SendEventOptions::default())
        .await
        .unwrap();
    let stored = kit.store().get_event(&sent.id).await.unwrap().unwrap();
    kit.close().await.unwrap();
    // A delivery set that all succeeded records nothing on the event.
    assert!(stored.delivery_results.is_empty());
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    let mail: Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(
        mail["content"],
        json!([
            {"type": "text/plain", "value": format!("Your receipt\nattachment.png\n{report}")},
            {"type": "text/html", "value": format!(
                "<p><b>Your receipt</b></p>\n<p><img src=\"cid:image-1\" alt=\"\"></p>\n\
                 <p><a href=\"{report}\">report.pdf</a></p>"
            )},
        ])
    );
    assert_eq!(
        mail["attachments"],
        json!([{
            "content": "iVBORw0KGgo=",
            "type": "image/png",
            "filename": "attachment.png",
            "disposition": "inline",
            "content_id": "image-1",
        }])
    );
}
