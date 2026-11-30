//! The provider in a room, end to end: an SMS channel built on it delivers
//! a room's message through a local fake of VoiceMeUp's endpoint, as an
//! integrator wires it, and the kit's telemetry reads the send's measure
//! (`roomkit.delivery.send_ms`) where Python writes one.

use std::sync::Arc;

use roomkit::model::{ChannelId, ChannelType, InboundMessage, RoomId, TextContent};
use roomkit::providers::sms::SmsProvider;
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, ProcessInboundOptions, RoomKit, RoomKitOptions,
    SmsChannelOptions, TransportProvider, sms_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply, Seen};
use serde_json::{Value, json};

use crate::{VoiceMeUpConfig, VoiceMeUpSms};

/// What a room's message "Hello" to +15145559999 does once the endpoint
/// answers `reply`: the requests the fake saw, and the measures the kit's
/// telemetry read, each `(name, unit, provider)`.
async fn delivered(reply: Reply) -> (Vec<Seen>, Vec<(String, String, Value)>) {
    let fake = Fake::serving(vec![reply]).await;
    let mut config = VoiceMeUpConfig::new("desk", "placeholder-not-a-key", "+15145551234");
    config.api_base_url = Some(format!("http://{}", fake.address));
    let provider = VoiceMeUpSms::new(config).unwrap();
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: Some(Arc::clone(&telemetry).into()),
        ..RoomKitOptions::default()
    });
    let ws = ChannelId::new("ws").unwrap();
    let sms = ChannelId::new("sms").unwrap();
    let options = RecordingTransportOptions::default();
    let transport = RecordingTransport::new(ws.clone(), ChannelType::WEBSOCKET, options);
    kit.register_channel(transport).unwrap();
    let channel = SmsChannelOptions {
        provider: Some(TransportProvider::sms(provider)),
        ..SmsChannelOptions::default()
    };
    kit.register_channel(sms_channel(sms.clone(), channel))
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
    kit.attach_channel(&room, &sms, attach).await.unwrap();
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

/// A measure of the kit's telemetry, of Python's provider.
fn measure(name: &str) -> (String, String, Value) {
    (
        name.to_owned(),
        "ms".to_owned(),
        json!("VoiceMeUpSMSProvider"),
    )
}

// Python's VoiceMeUpSMSProvider in an SMSChannel: the message is VoiceMeUp's
// form, the user and the token in it, to the binding's number and from the
// configuration's, each without its +; send_ms is written once the answer
// is read as JSON, before the core's measure of the whole delivery.
#[tokio::test]
async fn a_room_s_message_is_sent_through_voicemeup_and_measured() {
    let queued = r#"{"response_details": {"response_status": "success",
        "response_messages": {"message": [{"code": "queued_sms_hash", "_content": "h-1"}]}}}"#;
    let (seen, measures) = delivered(answer(200, "application/json", queued)).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].target, "/api/v1.1/json/queue_sms");
    let form: Vec<(String, String)> = url::form_urlencoded::parse(&seen[0].body)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let sent = [
        ("username", "desk"),
        ("auth_token", "placeholder-not-a-key"),
        ("source_number", "15145551234"),
        ("destination_number", "15145559999"),
        ("message", "Hello"),
    ];
    let sent = sent.map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(form, sent.to_vec());
    let expected = [
        measure("roomkit.delivery.send_ms"),
        measure("roomkit.delivery.duration_ms"),
    ];
    assert_eq!(measures, expected.to_vec());
}

// Python's name, the name of its class, and its from_number: what the
// channel reports of its provider, and the sender of a send that names
// none.
#[test]
fn the_provider_goes_by_python_s_name_and_sends_from_its_number() {
    let config = VoiceMeUpConfig::new("desk", "placeholder-not-a-key", "+15145551234");
    let provider = VoiceMeUpSms::new(config).unwrap();
    assert_eq!(SmsProvider::name(&provider), "VoiceMeUpSMSProvider");
    assert_eq!(provider.from_number(), "+15145551234");
    assert!(!format!("{provider:?}").contains("placeholder-not-a-key"));
}

// Python writes send_ms after raise_for_status and the answer's JSON: a
// refusal, an answer that is no JSON (whose error ends the delivery before
// the core measures it) and a request that got no answer are not measured.
#[tokio::test]
async fn only_an_answer_of_success_read_as_json_is_measured() {
    let core_alone = vec![measure("roomkit.delivery.duration_ms")];
    let (_, refused) = delivered(answer(401, "application/json", "{}")).await;
    assert_eq!(refused, core_alone);
    let (_, unread) = delivered(answer(200, "text/html", "<html/>")).await;
    assert_eq!(unread, Vec::new());
    let (_, lost) = delivered(Reply::Refused).await;
    assert_eq!(lost, core_alone);
}
