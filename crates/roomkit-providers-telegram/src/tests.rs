//! The provider in a room, end to end: a Telegram channel built on it
//! delivers a room's Markdown message through a local fake of the Bot API,
//! as an integrator wires it, to the chat its binding names as an integer;
//! the kit's telemetry reads the send's measure under Python's name.

use std::sync::Arc;

use roomkit::model::{ChannelId, ChannelType, InboundMessage, RoomId, TextContent};
use roomkit::providers::telegram::TelegramProvider;
use roomkit::telemetry::MockTelemetryProvider;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, ProcessInboundOptions, RoomKit, RoomKitOptions,
    TelegramChannelOptions, TransportProvider, telegram_channel,
};
use roomkit_providers_client::harness::fake::{Body, Fake, Reply};
use serde_json::{Value, json};

use crate::{TelegramBot, TelegramConfig};

// Python's TelegramBotProvider in a TelegramChannel: the message's Markdown
// is sent as its plain text and entities to the binding's telegram_chat_id
// (an integer, written as a string), on the token's path; send_ms is
// written under TelegramBotProvider, and the delivery's result names the
// message's id.
#[tokio::test]
async fn a_room_s_markdown_message_is_sent_with_its_entities_and_measured() {
    let taken = json!({"ok": true, "result": {"message_id": 501, "date": 1}}).to_string();
    let reply = Reply::Answer {
        status: 200,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Whole(taken.into_bytes()),
    };
    let fake = Fake::serving(vec![reply]).await;
    let mut config = TelegramConfig::new("123:placeholder-not-a-token");
    config.api_base_url = format!("http://{}", fake.address);
    let provider = TelegramBot::new(config).unwrap();
    assert_eq!(TelegramProvider::name(&provider), "TelegramBotProvider");
    let telemetry = Arc::new(MockTelemetryProvider::default());
    let kit = RoomKit::new(RoomKitOptions {
        telemetry: Some(Arc::clone(&telemetry).into()),
        ..RoomKitOptions::default()
    });
    let ws = ChannelId::new("ws").unwrap();
    let tg = ChannelId::new("tg").unwrap();
    let options = RecordingTransportOptions::default();
    kit.register_channel(RecordingTransport::new(
        ws.clone(),
        ChannelType::WEBSOCKET,
        options,
    ))
    .unwrap();
    let channel = TelegramChannelOptions {
        provider: Some(TransportProvider::telegram(provider)),
    };
    kit.register_channel(telegram_channel(tg.clone(), channel))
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
        metadata: serde_json::from_value(json!({"telegram_chat_id": -100_777})).unwrap(),
        ..AttachChannelOptions::default()
    };
    kit.attach_channel(&room, &tg, attach).await.unwrap();
    let message = InboundMessage::new(ws, "u1", TextContent::new("**Hello** `there`"));
    let inbound = ProcessInboundOptions {
        room_id: Some(room),
        ..ProcessInboundOptions::default()
    };
    let result = kit.process_inbound(message, inbound).await.unwrap();
    kit.close().await.unwrap();

    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].target,
        "/bot123:placeholder-not-a-token/sendMessage"
    );
    let body: Value = serde_json::from_slice(&seen[0].body).unwrap();
    let sent = json!({
        "chat_id": "-100777",
        "text": "Hello there",
        "entities": [
            {"type": "bold", "offset": 0, "length": 5},
            {"type": "code", "offset": 6, "length": 5},
        ],
    });
    assert_eq!(body, sent);
    let measures: Vec<Value> = telemetry
        .metrics()
        .into_iter()
        .filter(|(name, ..)| name == "roomkit.delivery.send_ms")
        .map(|(_, _, _, attributes)| attributes["provider"].clone())
        .collect();
    assert_eq!(measures, vec![json!("TelegramBotProvider")]);
    let answered = result.delivery_results[&tg].provider_result.as_ref();
    assert_eq!(
        answered.unwrap().provider_message_id.as_deref(),
        Some("501")
    );
}
