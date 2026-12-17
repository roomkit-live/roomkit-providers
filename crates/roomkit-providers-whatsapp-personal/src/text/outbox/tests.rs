use super::*;
use crate::{
    Session,
    text::{
        TextOptions, buttons,
        inbox::incoming,
        open,
        tests::{Result, direct, received},
    },
};
use std::sync::Arc;
use whatsapp_rust::{NodeBuilder, test_support::CallFixture};

#[test]
fn cancelling_a_queued_voice_note_closes_the_request_before_upload() {
    let (endpoint, service) = open(TextOptions::default());
    assert!(endpoint.voice_note("123@lid", &[], 24000).is_err());
    let cancelled = endpoint.voice_note("123@lid", &[0, 0], 24000).unwrap();
    cancelled.cancel();
    assert!(service.requests.try_recv().unwrap().result.is_closed());
}

#[tokio::test]
async fn send_waits_for_its_message_ack_and_propagates_rejection() -> Result {
    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let (_, service) = open(TextOptions {
        self_chat: true,
        ..TextOptions::default()
    });
    service.register(client);
    let reply = ("Québec".to_owned(), ButtonAction::Reply("local".into()));
    let link = (
        "Map".to_owned(),
        ButtonAction::Url("https://example.org/map".into()),
    );
    for (expected, options) in [
        ("acknowledged", vec![]),
        ("rejected", vec![]),
        ("acknowledged", vec![reply.clone()]),
        ("acknowledged", vec![link.clone()]),
        ("acknowledged", vec![reply.clone(), link.clone()]),
        ("rejected", vec![reply, link]),
    ] {
        let card = !options.is_empty();
        let has_reply = options
            .iter()
            .any(|(_, action)| matches!(action, ButtonAction::Reply(_)));
        let content = if card {
            Body::Buttons(Buttons::new("Where?".into(), options).unwrap())
        } else {
            Body::Text("synthetic text".to_owned())
        };
        let observe = client.wait_for_sent_node(NodeFilter::tag("message"));
        let operation = send(
            client,
            "15550002222",
            fixture.peer(),
            content,
            Duration::from_secs(5),
            Some(&service.inbox),
        );
        tokio::pin!(operation);
        let stanza = tokio::select! {
            result = &mut operation => panic!("finished before ack: {result:?}"),
            sent = timeout(Duration::from_secs(3), observe) => sent??,
        };
        let node = stanza.as_node_ref();
        assert_eq!(node.attrs().jid("to"), *fixture.peer());
        assert!(node.get_optional_child("participants").is_some());
        if card {
            let flow = node
                .get_optional_child("biz")
                .unwrap()
                .get_optional_child("interactive")
                .unwrap()
                .get_optional_child("native_flow")
                .unwrap();
            assert_eq!(
                flow.attrs().optional_string("name").as_deref(),
                Some("mixed")
            );
            assert!(node.get_optional_child("bot").is_none());
        }
        let id = node.attrs().optional_string("id").unwrap().into_owned();
        // Even a copy with a bare sender JID arriving before the ACK
        // cannot turn this session's output into another agent turn.
        let mut echo = direct();
        echo.source.is_from_me = true;
        echo.source.sender = echo.source.chat.clone();
        echo.id = id.as_str().into();
        assert!(incoming(&received(echo, Message::text("echo")), &service.inbox).is_none());
        let ack =
            |class: &str, id: &str| NodeBuilder::new("ack").attr("class", class).attr("id", id);
        fixture.inject(ack("call", &id).build()).await?;
        fixture.inject(ack("message", "other").build()).await?;
        assert!(
            timeout(Duration::from_millis(20), &mut operation)
                .await
                .is_err()
        );
        let mut response = ack("message", &id);
        if expected == "rejected" {
            response = response.attr("error", "403");
        }
        fixture.inject(response.build()).await?;
        assert_eq!(
            timeout(Duration::from_secs(2), operation).await?,
            (expected, Some(id.clone()))
        );
        if card {
            let reply = buttons::test_reply(&format!("rk:{id}:0"), &id);
            let tap = service
                .inbox
                .cards
                .select(&reply, fixture.peer(), fixture.peer());
            assert_eq!(tap.is_some(), has_reply && expected == "acknowledged");
        }
    }
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn missing_ack_is_unconfirmed_without_resend() -> Result {
    let fixture = CallFixture::new().await?;
    let (status, id) = send(
        fixture.client(),
        "15550002222",
        fixture.peer(),
        Body::Text("hello".into()),
        Duration::from_millis(500),
        None,
    )
    .await;
    assert_eq!(status, "unconfirmed");
    let sent = fixture.outgoing_stanzas()?;
    let texts: Vec<_> = sent.iter().filter(|node| node.tag == "message").collect();
    assert_eq!(texts.len(), 1);
    assert_eq!(
        texts[0]
            .as_node_ref()
            .attrs()
            .optional_string("id")
            .as_deref(),
        id.as_deref()
    );
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn outbound_only_uses_one_command_without_subscription() -> Result {
    let fixture = CallFixture::new().await?;
    fixture.cache_peer_phone("12025550123").await;
    let stop = CancellationToken::new();
    let (session, mut worker) = Session::channels(true, stop.clone());
    assert!(worker.text.is_none() && session.text.is_none());
    let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
    let exercise = async {
        while session.state() != "ready" {
            tokio::task::yield_now().await;
        }
        let observe = fixture
            .client()
            .wait_for_sent_node(NodeFilter::tag("message"));
        assert!(session.send_text_once("1111@lid", "no".into()).is_err());
        let pending = session
            .send_text_once("+12025550123", "once".into())
            .unwrap();
        assert!(
            session
                .send_text_once("+12025550123", "again".into())
                .is_err()
        );
        let sent = observe.await.unwrap();
        let id = sent
            .as_node_ref()
            .attrs()
            .optional_string("id")
            .unwrap()
            .into_owned();
        assert!(pending.poll().is_none());
        fixture
            .inject(
                NodeBuilder::new("ack")
                    .attr("id", &id)
                    .attr("class", "message")
                    .build(),
            )
            .await
            .unwrap();
        (pending, id)
    };
    let (done, (pending, id)) = timeout(Duration::from_secs(4), async {
        tokio::join!(drive, exercise)
    })
    .await?;
    done.unwrap();
    assert_eq!(pending.poll(), Some(("acknowledged", Some(id))));
    fixture.shutdown().await?;
    Ok(())
}
