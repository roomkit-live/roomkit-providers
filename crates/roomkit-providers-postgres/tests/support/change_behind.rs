//! A change committed while its message is still being sent, on a kit with a
//! concrete durable store: the change's delivery, behind the message's in the
//! room, reads the platform's ids the message's delivery left (RFC §5.13,
//! §6.6), which the store records alone.
//!
//! Python: `tests/test_native_changes.py::TestTheIdsAreKept::
//! test_a_change_right_after_its_target_reads_the_target_s_ids`.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use roomkit::model::{
    ChannelId, ChannelType, EditContent, EventContent, EventType, ParticipantId, ProviderResult,
    RoomEvent, RoomId, TextContent,
};
use roomkit::providers::telegram::TelegramProvider;
use roomkit::store::ListEventsOptions;
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, ChannelError, ConversationStore, CreateRoomOptions, RoomKit,
    RoomKitOptions, SendEventOptions, TelegramChannelOptions, TransportProvider, telegram_channel,
};
use tokio::sync::Notify;

/// A Telegram provider that changes a message by Telegram's ids: it keeps
/// what it is handed, answers each send with the id 70, and holds the first
/// until it is released.
#[derive(Clone, Default)]
struct Held {
    handed: Arc<Mutex<Vec<EventContent>>>,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl TelegramProvider for Held {
    async fn send(&self, event: &RoomEvent, _to: &str) -> Result<ProviderResult, ChannelError> {
        let first = {
            let mut handed = self.handed.lock().unwrap();
            handed.push(event.content.clone());
            handed.len() == 1
        };
        if first {
            self.entered.notify_one();
            self.release.notified().await;
        }
        let mut result = ProviderResult::new(true);
        result.provider_message_id = Some("70".to_owned());
        Ok(result)
    }

    fn changes_by_provider_message_id(&self) -> bool {
        true
    }
}

fn channel(id: &str) -> ChannelId {
    ChannelId::new(id).unwrap()
}

fn said(event_type: EventType) -> SendEventOptions {
    SendEventOptions {
        event_type,
        participant_id: Some(ParticipantId::new("u1").unwrap()),
        ..SendEventOptions::default()
    }
}

/// What `reached` gives, once it gives something.
async fn once<T, F: Future<Output = Option<T>>>(reached: impl Fn() -> F) -> T {
    let polled = async {
        loop {
            if let Some(reached) = reached().await {
                return reached;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), polled)
        .await
        .unwrap()
}

/// The room's first event of `event_type`, once the store holds it.
async fn once_stored<S: ConversationStore>(
    kit: &RoomKit<S>,
    room_id: &RoomId,
    event_type: EventType,
) -> RoomEvent {
    once(|| async {
        let events = kit
            .store()
            .list_events(room_id, ListEventsOptions::default());
        let events = events.await.unwrap();
        events.into_iter().find(|event| event.r#type == event_type)
    })
    .await
}

pub(crate) async fn exercise<S: ConversationStore>(store: S) {
    // Python's SQLiteStore and PostgresStore say their record writes the
    // map alone: the ids are then recorded before the message's delivery
    // leaves its place.
    assert!(store.records_delivery_results_alone());
    let kit = RoomKit::new(RoomKitOptions::with_store(store));
    let held = Held::default();
    let ws = RecordingTransport::new(
        channel("ws"),
        ChannelType::WEBSOCKET,
        RecordingTransportOptions::default(),
    );
    let provider = Some(TransportProvider::telegram(held.clone()));
    let tg = telegram_channel(channel("tg"), TelegramChannelOptions { provider });
    kit.register_channel(ws).unwrap();
    kit.register_channel(tg).unwrap();
    let room_id = RoomId::new("room-1").unwrap();
    let create = CreateRoomOptions {
        room_id: Some(room_id.clone()),
        ..CreateRoomOptions::default()
    };
    kit.create_room(create).await.unwrap();
    let ws_id = channel("ws");
    kit.attach_channel(&room_id, &ws_id, AttachChannelOptions::default())
        .await
        .unwrap();
    let attach = AttachChannelOptions {
        metadata: serde_json::from_value(serde_json::json!({"telegram_chat_id": "9"})).unwrap(),
        ..AttachChannelOptions::default()
    };
    kit.attach_channel(&room_id, &channel("tg"), attach)
        .await
        .unwrap();

    let sending = kit.send_event(
        &room_id,
        &ws_id,
        TextContent::new("Hello"),
        said(EventType::Message),
    );
    // The edit is committed while the message is held in its send.
    let editing = async {
        held.entered.notified().await;
        let target = once_stored(&kit, &room_id, EventType::Message).await;
        let edit = EditContent::new(target.id, TextContent::new("Hi"));
        kit.send_event(&room_id, &ws_id, edit, said(EventType::Edit))
            .await
            .unwrap()
    };
    // The message is released once the edit is in the store.
    let releasing = async {
        once_stored(&kit, &room_id, EventType::Edit).await;
        held.release.notify_one();
    };
    let (hello, _, ()) = tokio::join!(sending, editing, releasing);
    let hello = hello.unwrap();
    kit.close().await.unwrap();

    let handed = held.handed.lock().unwrap().clone();
    let edited = EditContent {
        target_provider_message_ids: Some(vec!["70".to_owned()]),
        ..EditContent::new(hello.id, TextContent::new("Hi"))
    };
    assert_eq!(
        handed,
        [
            EventContent::Text(TextContent::new("Hello")),
            EventContent::Edit(edited),
        ]
    );
}
