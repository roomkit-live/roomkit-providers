use super::*;
use crate::text::{
    TextOptions,
    inbox::incoming,
    open,
    tests::{Result, direct, outcome, received},
};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    prelude::{MessageBuilderExt, SendRequest},
    test_support::CallFixture,
    waproto::whatsapp::Message,
};

#[tokio::test]
async fn group_typing_and_pause_use_only_the_group_address() -> Result {
    let fixture = CallFixture::new().await?;
    let (endpoint, service) = open(TextOptions {
        groups: true,
        ..TextOptions::default()
    });
    let client = fixture.client();
    service.register(client);
    let stop = CancellationToken::new();
    let exercise = async {
        for active in [true, false] {
            let pending = endpoint.send_typing("123-456@g.us", active).unwrap();
            assert_eq!(outcome(&pending).await, ("sent", None));
            assert_eq!(pending.typing_route(), Some("group"));
        }
        stop.cancel();
    };
    timeout(Duration::from_secs(3), async {
        tokio::join!(service.run(client, "15550002222", &stop), exercise);
    })
    .await?;
    let frames = fixture.outgoing_stanzas()?;
    let states: Vec<_> = frames.iter().filter(|n| n.tag == "chatstate").collect();
    assert_eq!(states.len(), 2);
    for (node, state) in states.iter().zip(["composing", "paused"]) {
        assert_eq!(node.as_node_ref().attrs().jid("to"), Jid::group("123-456"));
        assert!(node.as_node_ref().get_optional_child(state).is_some());
    }
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn private_voice_notes_and_recording_stay_on_the_private_route() -> Result {
    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let (endpoint, service) = open(TextOptions {
        groups: true,
        ..Default::default()
    });
    service.register(client);
    assert!(endpoint.send_recording("123@g.us", true).is_err());
    assert!(endpoint.voice_note("123@g.us", &[0, 0], 24000).is_err());
    for active in [true, false] {
        let pending = endpoint.send_recording("123@lid", active).unwrap();
        service
            .typing
            .try_recv()
            .unwrap()
            .dispatch(client, "15550002222")
            .await;
        assert_eq!(pending.poll(), Some(("sent", None)));
        let wire = fixture.outgoing_stanzas()?;
        let sent = wire
            .iter()
            .rfind(|n| n.tag == "chatstate")
            .unwrap()
            .as_node_ref();
        assert_eq!(sent.attrs().jid("to"), Jid::lid("123"));
        if active {
            let state = sent.get_optional_child("composing").unwrap();
            assert_eq!(
                state.attrs().optional_string("media").as_deref(),
                Some("audio")
            );
        } else {
            assert!(sent.get_optional_child("paused").is_some());
        }
    }
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn read_receipts_name_the_delivered_chat_and_only_known_incoming_messages() -> Result {
    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let (endpoint, service) = open(TextOptions {
        groups: true,
        ..TextOptions::default()
    });
    service.register(client);
    let deliver = |chat: Jid, id: &str, own: bool, offline: bool| {
        let mut info = direct();
        info.source.is_group = chat.server == Server::Group;
        info.source.chat = chat;
        info.id = id.into();
        info.is_offline = offline;
        let mut text = incoming(&received(info, Message::text("Hi")), &service.inbox).unwrap();
        text.is_from_me = own;
        service.inbox.incoming.try_send(text).unwrap();
        endpoint.read().unwrap().unwrap()
    };
    let group = Jid::group("123-456");
    let peer = Jid::lid("111111111111111");
    let sender = peer.to_string();
    let own = deliver(group.clone(), "OWN", true, false);
    assert!(endpoint.mark_read(&own.chat_jid, &sender, "OWN").is_err());
    let start = fixture.outgoing_stanzas()?.len();
    for (chat, id, offline) in [
        (&peer, "WA1", false),
        (&peer, "WA2", true),
        (&group, "WA3", false),
    ] {
        let text = deliver(chat.clone(), id, false, offline);
        assert!(
            endpoint
                .mark_read(&text.chat_jid, &sender, "other")
                .is_err()
        );
        assert!(endpoint.mark_read("999@g.us", &sender, id).is_err());
        assert!(endpoint.mark_read(&text.chat_jid, "999@lid", id).is_err());
        let pending = endpoint.mark_read(&text.chat_jid, &sender, id)?;
        let request = service.typing.try_recv()?;
        request.dispatch(client, "15550002222").await;
        assert_eq!(pending.poll(), Some(("sent", None)));
        let wire = fixture.outgoing_stanzas()?;
        let node = wire.last().unwrap().as_node_ref();
        assert_eq!(node.tag.as_ref(), "receipt");
        assert_eq!(node.attrs().jid("to"), *chat);
        assert_eq!(
            node.attrs().optional_string("type").as_deref(),
            Some("read")
        );
        assert_eq!(node.attrs().optional_string("id").as_deref(), Some(id));
        assert_eq!(
            node.attrs().optional_string("participant").as_deref(),
            (chat.server == Server::Group).then_some(sender.as_str())
        );
    }
    assert_eq!(fixture.outgoing_stanzas()?.len(), start + 3);
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn typing_keeps_phone_numbers_until_the_account_migrates() -> Result {
    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let peer_phone = fixture.cache_peer_phone("12025550123").await;
    assert!(!client.is_lid_migrated().await);
    let (endpoint, service) = open(TextOptions::default());
    service.register(client);
    assert!(endpoint.send_typing("123@g.us", true).is_err());
    // The fixture has already sent its own presence during login.
    let start = fixture.outgoing_stanzas()?.len();
    let stop = CancellationToken::new();
    let exercise = async {
        let phone = client.pn().unwrap().to_non_ad();
        let lid = client.lid().unwrap().to_non_ad();
        let own_lid = lid.to_string();
        for (target, active, chat) in [
            ("+15550002222", true, phone.clone()),
            ("15550002222@s.whatsapp.net", false, phone),
            (own_lid.as_str(), true, lid),
            ("+12025550123", true, peer_phone),
            ("12025550123@lid", false, Jid::lid("12025550123")),
        ] {
            let tag = if active { "composing" } else { "paused" };
            let pending = endpoint.send_typing(target, active).unwrap();
            assert_eq!(outcome(&pending).await, ("sent", None));
            assert_eq!(
                pending.typing_route(),
                Some(if chat.is_lid() { "lid" } else { "pn" })
            );
            let wire = fixture.outgoing_stanzas().unwrap();
            let sent = wire.iter().rfind(|n| n.tag == "chatstate").unwrap();
            let node = sent.as_node_ref();
            assert_eq!(node.attrs().jid("to"), chat);
            assert!(node.get_attr("from").is_none());
            assert!(node.get_optional_child(tag).is_some());
        }
        stop.cancel();
    };
    timeout(Duration::from_secs(3), async {
        tokio::join!(service.run(client, "15550002222", &stop), exercise);
    })
    .await?;
    let wire = fixture.outgoing_stanzas()?;
    let updates = &wire[start..];
    assert_eq!(updates.iter().filter(|n| n.tag == "chatstate").count(), 5);
    assert!(
        !updates
            .iter()
            .any(|n| n.tag == "message" || n.tag == "presence")
    );
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn typing_follows_the_direct_message_address_on_migrated_accounts() -> Result {
    check_typing_sequence(false).await
}

#[tokio::test]
async fn typing_and_both_markers_target_the_same_linked_account() -> Result {
    check_typing_sequence(true).await
}

async fn check_typing_sequence(self_chat: bool) -> Result {
    use whatsapp_rust::store::commands::DeviceCommand;

    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let number = if self_chat {
        // Model our companion (1) sending to the fixture's other two
        // devices (primary 0 and companion 2) on the same account.
        client
            .persistence_manager()
            .process_command(DeviceCommand::SetLid(Some(
                fixture.peer().clone().with_device(1),
            )))
            .await;
        "15550002222"
    } else {
        "12025550123"
    };
    client
        .persistence_manager()
        .process_command(DeviceCommand::SetLidMigrated(true))
        .await;
    let own = client.pn().unwrap().to_non_ad();
    let own_lid = client.lid().unwrap().to_non_ad();
    assert_eq!(typing_target(client, "15550002222", own).await, own_lid);
    for to in [Jid::pn("12025550124"), Jid::group("123"), own_lid] {
        assert_eq!(typing_target(client, "15550002222", to.clone()).await, to);
    }
    let phone = fixture.cache_peer_phone(number).await;
    let target = format!("+{number}");
    let (endpoint, service) = open(TextOptions {
        self_chat,
        ..TextOptions::default()
    });
    service.register(client);
    let stop = CancellationToken::new();
    let exercise = async {
        client
            .send(SendRequest::new(&phone, Message::text("START")))
            .await
            .unwrap();
        for active in [true, true, true, false] {
            let pending = endpoint.send_typing(&target, active).unwrap();
            assert_eq!(outcome(&pending).await, ("sent", None));
            assert_eq!(pending.typing_route(), Some("lid"));
        }
        client
            .send(SendRequest::new(&phone, Message::text("END")))
            .await
            .unwrap();
        stop.cancel();
    };
    timeout(Duration::from_secs(5), async {
        tokio::join!(service.run(client, "15550002222", &stop), exercise);
    })
    .await?;
    let wire = fixture.outgoing_stanzas()?;
    let sent: Vec<_> = wire
        .iter()
        .filter(|n| n.tag == "message" || n.tag == "chatstate")
        .collect();
    assert_eq!(sent.len(), 6);
    for (i, stanza) in sent.iter().enumerate() {
        let node = stanza.as_node_ref();
        assert_eq!(node.attrs().jid("to"), *fixture.peer(), "{}", stanza.tag);
        if i == 0 || i == 5 {
            assert_eq!(stanza.tag, "message");
        } else {
            assert_eq!(stanza.tag, "chatstate");
            assert!(
                node.get_optional_child(if i == 4 { "paused" } else { "composing" })
                    .is_some()
            );
        }
    }
    fixture.shutdown().await?;
    Ok(())
}
