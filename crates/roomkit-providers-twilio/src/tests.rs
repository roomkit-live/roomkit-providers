//! The provider in a room, end to end: an SMS channel built on it delivers
//! a room's message through a local fake of Twilio's endpoint, as an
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

use crate::{TwilioConfig, TwilioSms, TwilioWhatsApp};

/// What a room's message "Hello" to +15145559999 does once the endpoint
/// answers `reply`: the requests the fake saw, and the measures the kit's
/// telemetry read, each `(name, unit, provider)`.
async fn delivered(reply: Reply) -> (Vec<Seen>, Vec<(String, String, Value)>) {
    routed(reply, false).await
}

async fn routed(reply: Reply, whatsapp: bool) -> (Vec<Seen>, Vec<(String, String, Value)>) {
    let fake = Fake::serving(vec![reply]).await;
    let mut config = TwilioConfig::new("AC1", "placeholder-not-a-key", "+15145551234");
    config.api_base_url = format!("http://{}", fake.address);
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
    let channel = if whatsapp {
        let provider = TwilioWhatsApp::new(config).unwrap();
        let options = roomkit::WhatsappChannelOptions {
            provider: Some(TransportProvider::whatsapp(provider)),
            ..roomkit::WhatsappChannelOptions::default()
        };
        roomkit::whatsapp_channel(sms.clone(), options)
    } else {
        let provider = TwilioSms::new(config).unwrap();
        let options = SmsChannelOptions {
            provider: Some(TransportProvider::sms(provider)),
            ..SmsChannelOptions::default()
        };
        sms_channel(sms.clone(), options)
    };
    kit.register_channel(channel).unwrap();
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
    (name.to_owned(), "ms".to_owned(), json!("TwilioSMSProvider"))
}

// Python's TwilioSMSProvider in an SMSChannel: the message is Twilio's form,
// to the binding's number, from the configuration's, with the account's
// Basic credentials; send_ms is written once the answer is read as JSON,
// before the core's measure of the whole delivery.
#[tokio::test]
async fn a_room_s_message_is_sent_through_twilio_and_measured() {
    let created = r#"{"sid": "SM0001", "status": "queued"}"#;
    let (seen, measures) = delivered(answer(201, "application/json", created)).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].target, "/2010-04-01/Accounts/AC1/Messages.json");
    let credentials = seen[0].basic("authorization");
    assert_eq!(credentials.as_deref(), Some("AC1:placeholder-not-a-key"));
    let form: Vec<(String, String)> = url::form_urlencoded::parse(&seen[0].body)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let sent = [
        ("To", "+15145559999"),
        ("Body", "Hello"),
        ("From", "+15145551234"),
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
    let config = TwilioConfig::new("AC1", "placeholder-not-a-key", "+15145551234");
    let provider = TwilioSms::new(config).unwrap();
    assert_eq!(SmsProvider::name(&provider), "TwilioSMSProvider");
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
    let (_, unread) = delivered(answer(201, "application/xml", "<Response/>")).await;
    assert_eq!(unread, Vec::new());
    let (_, lost) = delivered(Reply::Refused).await;
    assert_eq!(lost, core_alone);
}

#[tokio::test]
async fn whatsapp_addresses_both_parties_on_the_messages_api() {
    let created = r#"{"sid": "SM0001", "status": "queued"}"#;
    let (seen, _) = routed(answer(201, "application/json", created), true).await;
    assert_eq!(seen.len(), 1);
    let form: std::collections::HashMap<_, _> =
        url::form_urlencoded::parse(&seen[0].body).collect();
    assert_eq!(form["From"], "whatsapp:+15145551234");
    assert_eq!(form["To"], "whatsapp:+15145559999");
    assert_eq!(form["Body"], "Hello");
}
