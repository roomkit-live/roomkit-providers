//! The provider in a room, end to end: a Teams channel built on it sends a
//! room's message through a local fake of Microsoft's endpoints, as an
//! integrator wires it, then edits and deletes it by the activity id the
//! connector gave it.

use std::sync::Arc;
use std::time::Duration;

use roomkit::model::{
    ChannelId, ChannelType, DeleteContent, EditContent, EventType, ParticipantId, RoomId,
    TextContent,
};
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, RoomKit, RoomKitOptions, SendEventOptions,
    TeamsChannelOptions, TransportProvider, teams_channel,
};
use roomkit_providers_client::Pace;
use roomkit_providers_client::harness::fake::{Body, Fake, Reply};
use serde_json::{Map, Value, json};

use crate::provider::minted;
use crate::{BotFrameworkTeams, BotFrameworkTeamsOptions, TeamsConfig};

const LOGIN: &str = "https://login.microsoftonline.com";
const TENANT: &str = "d6d49420-f39b-4df7-a1dc-d59a935871db";
const CONVERSATION: &str = "19:general@thread.tacv2";

/// The connector's or Entra's answer of `body`.
fn answer(body: &Value) -> Reply {
    Reply::Answer {
        status: 200,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Body::Whole(body.to_string().into_bytes()),
    }
}

/// The bot's token, as Entra gives it: its tenant's configuration, then the
/// token.
fn token() -> [Reply; 2] {
    let configuration = json!({
        "token_endpoint": format!("{LOGIN}/{TENANT}/oauth2/v2.0/token"),
        "authorization_endpoint": format!("{LOGIN}/{TENANT}/oauth2/v2.0/authorize"),
        "issuer": format!("{LOGIN}/{TENANT}/v2.0"),
        "jwks_uri": format!("{LOGIN}/{TENANT}/discovery/v2.0/keys"),
    });
    let token = json!({
        "token_type": "Bearer",
        "expires_in": 3599,
        "ext_expires_in": 3599,
        "access_token": "bot-token-1",
    });
    [answer(&configuration), answer(&token)]
}

/// The message the bot received in the channel, whose reference it keeps.
fn received() -> Map<String, Value> {
    let received = json!({
        "type": "message",
        "id": "1700000000001",
        "channelId": "msteams",
        "serviceUrl": "https://smba.trafficmanager.net/amer/",
        "from": {"id": "29:alice", "name": "Alice"},
        "conversation": {"id": CONVERSATION, "conversationType": "channel"},
        "recipient": {"id": "28:bot", "name": "Bot"},
        "text": "hello",
    });
    serde_json::from_value(received).unwrap()
}

/// A room on a kit, a recording WebSocket channel `ws` and the Teams
/// channel `teams` on `provider` attached to it, for the conversation.
async fn room_with(provider: BotFrameworkTeams) -> (RoomKit, RoomId) {
    let kit = RoomKit::new(RoomKitOptions::default());
    let ws = ChannelId::new("ws").unwrap();
    let teams = ChannelId::new("teams").unwrap();
    let options = RecordingTransportOptions::default();
    let recording = RecordingTransport::new(ws.clone(), ChannelType::WEBSOCKET, options);
    kit.register_channel(recording).unwrap();
    let channel = TeamsChannelOptions {
        provider: Some(TransportProvider::teams(provider)),
    };
    kit.register_channel(teams_channel(teams.clone(), channel))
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
        metadata: serde_json::from_value(json!({"teams_conversation_id": CONVERSATION})).unwrap(),
        ..AttachChannelOptions::default()
    };
    kit.attach_channel(&room, &teams, attach).await.unwrap();
    (kit, room)
}

// Python: tests/test_teams.py::TestBotFrameworkChanges (RMK-2456, RFC
// §6.6, Appendix A.6). The provider changes an activity by Teams' ids, so
// its channel declares edits and deletes: the message's delivery keeps the
// id the connector gave it, the edit is a PUT of that activity and the
// delete a DELETE of it.
#[tokio::test]
async fn a_message_is_edited_then_deleted_by_its_teams_id_through_the_kit() {
    let activity = answer(&json!({"id": "1700000000099"}));
    let deleted = Reply::Answer {
        status: 200,
        headers: Vec::new(),
        body: Body::Whole(Vec::new()),
    };
    let [configuration, token] = token();
    let fake = Fake::serving(vec![
        configuration,
        token,
        activity.clone(),
        activity,
        deleted,
    ])
    .await;
    let pace = Pace {
        now: Arc::new(|| 1_767_225_600.0),
        wait: Arc::new(|_: Duration| Box::pin(std::future::ready(()))),
    };
    let config =
        json!({"app_id": "00000000-0000-0000-0000-0000000000b0", "app_password": "placeholder"});
    let config: TeamsConfig = serde_json::from_value(config).unwrap();
    let provider = BotFrameworkTeams::new(config, BotFrameworkTeamsOptions::default())
        .unwrap()
        .faked(fake.address, pace, minted(4), minted(1));
    provider
        .save_conversation_reference(&received())
        .await
        .unwrap();
    let (kit, room) = room_with(provider).await;
    let ws = ChannelId::new("ws").unwrap();
    let said = |event_type| SendEventOptions {
        event_type,
        participant_id: Some(ParticipantId::new("u1").unwrap()),
        ..SendEventOptions::default()
    };
    let hello = TextContent::new("Hello");
    let hello = kit.send_event(&room, &ws, hello, said(EventType::Message));
    let hello = hello.await.unwrap();
    let edit = EditContent::new(hello.id.clone(), TextContent::new("Hello, fixed"));
    kit.send_event(&room, &ws, edit, said(EventType::Edit))
        .await
        .unwrap();
    let delete = DeleteContent::new(hello.id);
    kit.send_event(&room, &ws, delete, said(EventType::Delete))
        .await
        .unwrap();
    kit.close().await.unwrap();

    let seen: Vec<(String, String, Value)> = fake.seen()[2..]
        .iter()
        .map(|seen| {
            let body = serde_json::from_slice(&seen.body).unwrap_or(Value::Null);
            (
                seen.method.clone(),
                seen.target.clone(),
                body["text"].clone(),
            )
        })
        .collect();
    let at = |activity: &str| {
        format!("/amer/v3/conversations/19%3Ageneral%40thread.tacv2/activities/{activity}")
    };
    let asked = [
        (
            "POST".to_owned(),
            at("00000000-0000-1000-8000-000000000001"),
            json!("Hello"),
        ),
        ("PUT".to_owned(), at("1700000000099"), json!("Hello, fixed")),
        ("DELETE".to_owned(), at("1700000000099"), Value::Null),
    ];
    assert_eq!(seen, asked);
}
