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
use roomkit_providers_client::multipart::{Written, parsed};
use serde_json::{Value, json};

use crate::{ElasticEmail, ElasticEmailConfig};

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
    let mut config = ElasticEmailConfig::new("placeholder-not-a-key", "desk@example.com");
    config.base_url = format!("http://{}/send", fake.address);
    let provider = ElasticEmail::new(config).unwrap();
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

// Python's test_a_composite_reaches_elastic_email_through_the_kit
// (RMK-2415): a rich text, a document given as a data: URI and a picture's
// link reach Elastic Email as one email, in order, the rich text's plain
// text its line of bodyText, the document a file of a multipart form after
// the fields.
#[tokio::test]
async fn a_composite_reaches_elastic_email_as_one_email_in_order() {
    let accepted = answer(
        200,
        "application/json",
        r#"{"success": true, "data": {"transactionid": "tx-1"}}"#,
    );
    let fake = Fake::serving(vec![accepted]).await;
    let (kit, room, ws) = room_on(&fake, None).await;
    let picture = "https://cdn.example.com/a.png?w=1&h=2";
    let mut receipt = MediaContent::new(
        "data:application/pdf;base64,JVBERi0xLjc=",
        "application/pdf",
    )
    .unwrap();
    receipt.filename = Some("receipt.pdf".to_owned());
    let mut rich = RichContent::new("<p><b>Your receipt</b></p>");
    rich.format = RichFormat::Html;
    rich.plain_text = Some("Your receipt".to_owned());
    let parts: Vec<EventContent> = vec![
        rich.into(),
        receipt.into(),
        MediaContent::new(picture, "image/png").unwrap().into(),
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
    let parts = parsed(&seen[0].body, &seen[0].headers["content-type"]).unwrap();
    // Each part as written: its name and file name within their quotes.
    let field = |name: &str, text: String| Written {
        name: Some(format!("\"{name}\"")),
        filename: None,
        content_type: None,
        data: text.into_bytes(),
    };
    let html = "<p><b>Your receipt</b></p>\n<p>receipt.pdf</p>\n\
                <p><img src=\"https://cdn.example.com/a.png?w=1&amp;h=2\" alt=\"\"></p>"
        .to_owned();
    assert_eq!(
        parts,
        vec![
            field("apikey", "placeholder-not-a-key".to_owned()),
            field("from", "desk@example.com".to_owned()),
            field("to", "alice@example.com".to_owned()),
            field("subject", "Your order".to_owned()),
            field("bodyText", format!("Your receipt\nreceipt.pdf\n{picture}")),
            field("bodyHtml", html),
            field("isTransactional", "true".to_owned()),
            Written {
                name: Some("\"filefoobarname\"".to_owned()),
                filename: Some("\"receipt.pdf\"".to_owned()),
                content_type: Some("application/pdf".to_owned()),
                data: b"%PDF-1.7".to_vec(),
            },
        ]
    );
}
