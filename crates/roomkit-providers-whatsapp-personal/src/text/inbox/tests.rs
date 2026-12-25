use super::*;
use crate::text::{
    open,
    tests::{Result, direct, received},
};
use whatsapp_rust::{
    prelude::{BatchOrigin, MessageBatch, MessageBuilderExt},
    test_support::CallFixture,
    wacore::time::Timestamp,
    waproto::whatsapp::{ContextInfo, Message},
};

#[test]
fn sdk_batch_preserves_order_sender_and_group_without_own_echo() {
    let (endpoint, service) = open(TextOptions {
        groups: true,
        ..TextOptions::default()
    });
    let mut group = direct();
    group.id = "WA2".into();
    group.is_offline = true;
    group.source.chat = Jid::group("123-456");
    group.source.sender_alt = Some(Jid::pn("12025550123"));
    group.source.is_group = true;
    let group = received(
        group,
        Message::text_with_context("réponse", ContextInfo::default()),
    );
    assert!(incoming(&group, &open(TextOptions::default()).1.inbox).is_none());
    let mut own = direct();
    own.source.is_from_me = true;
    let batch = MessageBatch::builder()
        .origin(BatchOrigin::OfflineDrain)
        .messages(Arc::from([
            received(direct(), Message::text("  Allô 👋\n")),
            received(own, Message::text("echo")),
            group,
        ]))
        .build();
    service.inbox.handle_event(Arc::new(Event::Messages(batch)));
    let first = endpoint.read().unwrap().unwrap();
    assert_eq!(first.sender_id, "111111111111111@lid");
    assert_eq!(first.raw_jid, first.sender_id);
    assert_eq!(first.chat_jid, first.sender_id);
    assert_eq!(first.body, "  Allô 👋\n");
    assert_eq!(first.push_name, "Chloé");
    assert_eq!(first.message_id, "WA1");
    assert!(!first.is_group);
    assert!(!first.is_offline);
    let second = endpoint.read().unwrap().unwrap();
    assert_eq!(second.message_id, "WA2");
    assert_eq!(second.body, "réponse");
    assert_eq!(second.raw_jid, first.raw_jid);
    assert_eq!(second.sender_id, "+12025550123");
    assert!(second.is_group);
    assert!(second.is_offline);
    assert_eq!(second.chat_jid, "123-456@g.us");
    assert!(endpoint.read().unwrap().is_none());
}

#[test]
fn live_only_filters_each_delivery_before_it_can_fill_the_inbox() {
    let (endpoint, service) = open(TextOptions {
        live_only: true,
        ..TextOptions::default()
    });
    let mut offline = direct();
    offline.is_offline = true;
    let pending = Arc::new(Event::Messages(
        MessageBatch::builder()
            .origin(BatchOrigin::Live)
            .messages(Arc::from([received(offline.clone(), Message::text("old"))]))
            .build(),
    ));
    // More than the entire inbox can arrive while the session starts.
    for _ in 0..257 {
        service.inbox.handle_event(Arc::clone(&pending));
    }
    let mixed = MessageBatch::builder()
        .origin(BatchOrigin::OfflineDrain)
        .messages(Arc::from([
            received(offline, Message::text("pending")),
            received(direct(), Message::text("new")),
        ]))
        .build();
    service.inbox.handle_event(Arc::new(Event::Messages(mixed)));
    let text = endpoint.read().unwrap().unwrap();
    assert_eq!(text.body, "new");
    assert!(!text.is_offline);
    assert!(endpoint.read().unwrap().is_none());
}

#[test]
fn offline_grace_only_covers_recent_private_messages_from_others() {
    let sent = |seconds_ago: i64| {
        let mut info = direct();
        info.is_offline = true;
        info.timestamp = Timestamp::from_secs(now_secs() - seconds_ago).unwrap();
        info
    };
    let mut group = sent(60);
    group.source.chat = Jid::group("123-456");
    group.source.is_group = true;
    let mut own = sent(60);
    own.source.is_from_me = true;
    let deliver = |service: &crate::text::Service| {
        let messages = [
            (sent(7200), "old"),
            (sent(-7200), "future"),
            (group.clone(), "group"),
            (own.clone(), "own"),
            (sent(1800), "recent"),
            (direct(), "live"),
        ];
        let batch = MessageBatch::builder()
            .origin(BatchOrigin::OfflineDrain)
            .messages(
                messages
                    .map(|(info, body)| received(info, Message::text(body)))
                    .into(),
            )
            .build();
        service.inbox.handle_event(Arc::new(Event::Messages(batch)));
    };
    for (seconds, expected) in [(0, vec!["live"]), (3600, vec!["recent", "live"])] {
        let (endpoint, service) = open(TextOptions {
            groups: true,
            live_only: true,
            offline_grace: Duration::from_secs(seconds),
            ..TextOptions::default()
        });
        deliver(&service);
        for body in expected {
            let text = endpoint.read().unwrap().unwrap();
            assert_eq!(text.body, body);
            assert!(!text.is_offline);
        }
        assert!(endpoint.read().unwrap().is_none());
    }
    // Without `live_only`, everything else keeps WhatsApp's flag.
    let (endpoint, service) = open(TextOptions {
        groups: true,
        offline_grace: Duration::from_secs(3600),
        ..TextOptions::default()
    });
    deliver(&service);
    let flags: Vec<_> = std::iter::from_fn(|| endpoint.read().unwrap())
        .map(|text| (text.body, text.is_offline))
        .collect();
    let expected = [
        ("old", true),
        ("future", true),
        ("group", true),
        ("recent", false),
        ("live", false),
    ];
    assert_eq!(
        flags,
        expected.map(|(body, offline)| (body.to_owned(), offline))
    );
}

#[tokio::test]
async fn own_group_messages_require_a_verified_other_device_and_exclude_our_sends() -> Result {
    let fixture = CallFixture::new().await?;
    let (endpoint, service) = open(TextOptions {
        groups: true,
        own_group_messages: true,
        live_only: true,
        ..TextOptions::default()
    });
    let mut phone = direct();
    phone.source.is_from_me = true;
    phone.source.sender = Jid::pn("15550002222");
    phone.source.chat = Jid::group("123-456");
    phone.source.is_group = true;
    let text = |info| received(info, Message::text("Matcha tu es là ?"));
    assert!(incoming(&text(phone.clone()), &service.inbox).is_none());
    service.register(fixture.client());
    for options in [
        TextOptions {
            groups: true,
            ..TextOptions::default()
        },
        TextOptions {
            own_group_messages: true,
            ..TextOptions::default()
        },
    ] {
        let (_, other) = open(options);
        other.register(fixture.client());
        assert!(incoming(&text(phone.clone()), &other.inbox).is_none());
    }
    let mut note = phone.clone();
    note.source.is_group = false;
    note.source.chat = note.source.sender.clone();
    let mut peer = phone.clone();
    peer.source.sender_alt = Some(phone.source.sender.clone());
    peer.source.sender = fixture.peer().clone();
    let mut wrong_domain = phone.clone();
    wrong_domain.source.sender = Jid::lid("15550002222");
    let mut local = phone.clone();
    local.source.sender = fixture.client().lid().unwrap();
    let mut offline = phone.clone();
    offline.is_offline = true;
    let mut echo = phone.clone();
    echo.id = "our-send".into();
    service.inbox.remember_send("our-send");
    let mut mismatched = phone.clone();
    mismatched.source.recipient = Some(fixture.peer().clone());
    let mut linked = phone.clone();
    linked.source.sender = Jid::lid_device("111111111111111", 2);
    linked.id = "WA2".into();
    let batch = MessageBatch::builder()
        .origin(BatchOrigin::Live)
        .messages(Arc::from([
            text(note),
            text(peer),
            text(wrong_domain),
            text(local),
            text(offline),
            text(echo),
            text(mismatched),
            text(phone),
            text(linked),
        ]))
        .build();
    service.inbox.handle_event(Arc::new(Event::Messages(batch)));
    for (id, sender) in [
        ("WA1", "15550002222@s.whatsapp.net"),
        ("WA2", "111111111111111@lid"),
    ] {
        let item = endpoint.read().unwrap().unwrap();
        assert!(item.is_from_me && item.is_group);
        assert_eq!(item.sender_id, "+15550002222");
        assert_eq!(item.message_id, id);
        assert_eq!(item.raw_jid, sender);
        assert_eq!(item.chat_jid, "123-456@g.us");
        assert!(
            endpoint
                .reply(&item.chat_jid, sender, id, "Oui !".to_owned())
                .is_ok()
        );
    }
    assert!(endpoint.read().unwrap().is_none());
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn self_chat_requires_our_chat_and_a_different_device() -> Result {
    let fixture = CallFixture::new().await?;
    let (endpoint, service) = open(TextOptions {
        self_chat: true,
        groups: true,
        live_only: true,
        ..TextOptions::default()
    });
    let mut phone = direct();
    phone.source.is_from_me = true;
    phone.source.sender = Jid::pn("15550002222");
    phone.source.chat = phone.source.sender.clone();
    let note = |info| received(info, Message::text("note"));
    // No identity yet, then a registered device with self-chat disabled.
    assert!(incoming(&note(phone.clone()), &service.inbox).is_none());
    let (_, defaults) = open(TextOptions::default());
    defaults.register(fixture.client());
    assert!(incoming(&note(phone.clone()), &defaults.inbox).is_none());
    service.register(fixture.client());

    let mut linked = direct();
    linked.source.is_from_me = true;
    linked.source.recipient = Some(linked.source.chat.clone());
    linked.source.recipient_alt = Some(phone.source.chat.clone());
    linked.id = "WA2".into();
    let mut mixed = linked.clone();
    mixed.source.chat = phone.source.chat.clone();
    mixed.source.recipient = Some(mixed.source.chat.clone());
    mixed.id = "WA3".into();
    let mut offline = phone.clone();
    offline.is_offline = true;
    let mut local = linked.clone();
    local.source.sender = fixture.client().lid().unwrap();
    let mut peer = phone.clone();
    peer.source.chat = fixture.peer().clone();
    peer.source.recipient = Some(peer.source.chat.clone());
    let mut group = phone.clone();
    group.source.chat = Jid::group("123-456");
    group.source.is_group = true;
    let mut wrong_domain = phone.clone();
    wrong_domain.source.chat = Jid::lid("15550002222");
    let mut other = phone.clone();
    other.source.sender = fixture.peer().clone();
    let mut misdirected = linked.clone();
    misdirected.source.recipient_alt = Some(Jid::pn("12025550123"));
    let batch = MessageBatch::builder()
        .origin(BatchOrigin::Live)
        .messages(Arc::from([
            note(offline),
            note(local),
            note(peer),
            note(group),
            note(wrong_domain),
            note(other),
            note(misdirected),
            note(phone),
            note(linked),
            note(mixed),
            note(direct()),
        ]))
        .build();
    service.inbox.handle_event(Arc::new(Event::Messages(batch)));
    for (id, chat) in [
        ("WA1", "15550002222@s.whatsapp.net"),
        ("WA2", "111111111111111@lid"),
        ("WA3", "15550002222@s.whatsapp.net"),
    ] {
        let text = endpoint.read().unwrap().unwrap();
        assert!(text.is_from_me);
        assert_eq!(text.sender_id, "+15550002222");
        assert_eq!(text.message_id, id);
        assert_eq!(text.chat_jid, chat);
    }
    assert!(!endpoint.read().unwrap().unwrap().is_from_me);
    assert!(endpoint.read().unwrap().is_none());
    fixture.shutdown().await?;
    Ok(())
}

#[test]
fn ignores_non_text_edits_status_and_unroutable_messages() {
    let (_, service) = open(TextOptions::default());
    let mut info = direct();
    info.source.sender = Jid::pn_device("12025550123", 3);
    info.source.chat = Jid::pn("12025550123");
    let text = |info| incoming(&received(info, Message::text("hey")), &service.inbox);
    assert_eq!(text(info.clone()).unwrap().sender_id, "+12025550123");
    for message in [Message::default(), Message::text("  ")] {
        assert!(incoming(&received(info.clone(), message), &service.inbox).is_none());
    }
    for chat in [
        Jid::pn("12025550124"),
        Jid::newsletter("123"),
        Jid::status_broadcast(),
    ] {
        let mut bad = info.clone();
        bad.source.chat = chat;
        assert!(text(bad).is_none());
    }
    info.is_status_stanza = true;
    assert!(text(info.clone()).is_none());
    info.is_status_stanza = false;
    info.edit = EditAttribute::MessageEdit;
    assert!(text(info).is_none());
}
