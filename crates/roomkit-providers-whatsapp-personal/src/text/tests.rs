//! Shared SDK fixtures and tests that cross queues on the same linked session.
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use whatsapp_rust::{
    NodeBuilder, NodeFilter,
    prelude::{
        BatchOrigin, Event, EventHandler, InboundMessage, Jid, MessageBatch, MessageBuilderExt,
        MessageInfo,
    },
    test_support::CallFixture,
    wacore::types::message::MessageSource,
    waproto::whatsapp::Message,
};

use super::{Inbox, Outcome, PendingText, TextOptions, open};
use crate::Session;

pub(super) type Result = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

pub(super) fn received(info: MessageInfo, message: Message) -> InboundMessage {
    InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message))
        .build()
}

pub(super) fn direct() -> MessageInfo {
    MessageInfo {
        source: MessageSource {
            sender: Jid::lid_device("111111111111111", 2),
            chat: Jid::lid("111111111111111"),
            ..Default::default()
        },
        id: "WA1".into(),
        push_name: "Chloé".into(),
        ..Default::default()
    }
}

pub(super) async fn outcome(pending: &PendingText) -> Outcome {
    loop {
        if let Some(status) = pending.poll() {
            return status;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn typing_can_complete_while_a_message_waits_for_its_ack() -> Result {
    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let (endpoint, service) = open(TextOptions::default());
    service.register(client);
    let stop = CancellationToken::new();
    let peer = fixture.peer().to_string();
    let written = client.wait_for_sent_node(NodeFilter::tag("message"));
    let pending = endpoint.submit(&peer, "waiting for ack".into())?;
    let exercise = async {
        // Withhold the ACK until the independent chat-state queue has drained.
        let sent = written.await.unwrap();
        let id = sent
            .as_node_ref()
            .attrs()
            .optional_string("id")
            .unwrap()
            .into_owned();
        let typing = endpoint.send_typing(&peer, true).unwrap();
        assert_eq!(outcome(&typing).await, ("sent", None));
        assert!(pending.poll().is_none());
        fixture
            .inject(
                NodeBuilder::new("ack")
                    .attr("class", "message")
                    .attr("id", &id)
                    .build(),
            )
            .await
            .unwrap();
        assert_eq!(outcome(&pending).await, ("acknowledged", Some(id)));
        stop.cancel();
    };
    timeout(Duration::from_secs(4), async {
        tokio::join!(service.run(client, "15550002222", &stop), exercise);
    })
    .await?;
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn mismatched_account_blocks_both_messages_and_activity() -> Result {
    let fixture = CallFixture::new().await?;
    let client = fixture.client();
    let (endpoint, service) = open(TextOptions::default());
    service.register(client);
    let other = "15550001111";
    assert!(endpoint.ready("15550002222"));
    assert!(!endpoint.ready(other));
    let peer = fixture.peer().to_string();
    let message = endpoint.submit(&peer, "wrong account".into())?;
    let state = endpoint.send_typing(&peer, true)?;
    let stop = CancellationToken::new();
    let exercise = async {
        for action in [&message, &state] {
            assert_eq!(outcome(action).await, ("unavailable", None));
        }
        stop.cancel();
    };
    timeout(Duration::from_secs(4), async {
        tokio::join!(service.run(client, other, &stop), exercise);
    })
    .await?;
    assert!(
        !fixture
            .outgoing_stanzas()?
            .iter()
            .any(|n| n.tag == "message" || n.tag == "chatstate")
    );
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn incoming_offer_uses_the_shared_line_and_releases_it_on_setup_failure() -> Result {
    incoming(false).await
}

#[tokio::test]
async fn direct_video_requires_a_matching_ticket_and_releases_the_shared_line() -> Result {
    incoming(true).await
}

async fn incoming(video: bool) -> Result {
    let fixture = CallFixture::new().await?;
    let stop = CancellationToken::new();
    let (mut session, mut worker) = Session::channels(false, stop.clone());
    let (endpoint, service) = open(TextOptions::default());
    service.register(fixture.client());
    let _subscription = fixture
        .client()
        .subscribe_handler(Arc::<Inbox>::clone(&service.inbox));
    session.text = Some(endpoint);
    worker.text = Some(service);
    let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
    let exercise = async {
        while session.state() != "ready" {
            tokio::task::yield_now().await;
        }
        let mut media = vec![
            NodeBuilder::new("audio")
                .attr("enc", "opus")
                .attr("rate", "16000")
                .build(),
        ];
        if video {
            assert_eq!(session.read_av_call().unwrap(), None);
            media.push(
                NodeBuilder::new("video")
                    .attr("dec", "H264")
                    .attr("enc", "h.264")
                    .build(),
            );
        } else {
            assert_eq!(session.read_call().unwrap(), None);
        }
        // Use production signaling ingress but omit the encrypted media block.
        // Even a recognized caller must not open a network media connection here.
        fixture
            .inject(
                NodeBuilder::new("call")
                    .attr("from", fixture.peer().clone())
                    .attr("id", "OFFER")
                    .attr("t", "1766847151")
                    .children([NodeBuilder::new("offer")
                        .attr("call-creator", fixture.peer().clone())
                        .attr("caller_pn", Jid::pn("12025550123"))
                        .attr("call-id", "INBOUND")
                        // Also present on direct audio offers in the SDK's
                        // offer_audio_only example, without a group snapshot.
                        .attr("joinable", "1")
                        .children(media)
                        .build()])
                    .build(),
            )
            .await
            .unwrap();
        let (ticket, caller) = if video {
            let (ticket, caller, is_video) = session.read_av_call().unwrap().unwrap();
            assert!(is_video);
            assert!(session.answer_call(ticket).is_err());
            (ticket, caller)
        } else {
            session.read_call().unwrap().unwrap()
        };
        assert_eq!(session.read_call_event().unwrap(), Some("listening"));
        assert_eq!(session.read_call_event().unwrap(), Some("direct_joinable"));
        assert_eq!(caller, fixture.peer().to_non_ad().to_string());
        assert!(!session.line_busy());
        let line = if video {
            session.answer_video_call(ticket).unwrap()
        } else {
            session.answer_call(ticket).unwrap()
        };
        assert_eq!(line.video.get().is_some(), video);
        assert!(session.answer_video_call(ticket).is_err());
        assert!(session.line_busy());
        assert!(session.answer_call(ticket).is_err());
        assert!(session.open_line().is_err());
        while !line.finished() {
            tokio::task::yield_now().await;
        }
        assert_eq!(line.failure(), Some("media_setup"));
        assert_eq!(session.state(), "ready");
        assert!(!session.line_busy());
        session.close();
    };
    timeout(
        Duration::from_secs(4),
        Box::pin(async {
            let (result, ()) = tokio::join!(drive, exercise);
            result.unwrap();
        }),
    )
    .await?;
    fixture.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn shared_call_can_end_without_closing_the_text_session() -> Result {
    shared_call(false).await
}

#[tokio::test]
async fn outgoing_video_advertises_h264_alongside_audio() -> Result {
    shared_call(true).await
}

async fn check_offer(line: &Session, fixture: &CallFixture, video: bool) {
    if video {
        line.dial_video("+12025550123").unwrap();
    } else {
        line.dial("+12025550123").unwrap();
    }
    let pending = fixture.next_offer().await.unwrap();
    let node = pending.stanza().as_node_ref();
    let offer = node.get_optional_child("offer").unwrap();
    assert!(offer.get_optional_child("audio").is_some());
    let camera = offer.get_optional_child("video");
    assert_eq!(camera.is_some(), video);
    if let Some(camera) = camera {
        assert_eq!(
            camera.attrs().optional_string("dec").as_deref(),
            Some("H264")
        );
    }
    pending.complete().unwrap();
}

async fn shared_call(video: bool) -> Result {
    let fixture = CallFixture::new().await?;
    fixture.cache_peer_phone("12025550123").await;
    let stop = CancellationToken::new();
    let (mut session, mut worker) = Session::channels(false, stop.clone());
    let (endpoint, service) = open(TextOptions::default());
    let inbox = Arc::clone(&service.inbox);
    service.register(fixture.client());
    session.text = Some(endpoint);
    worker.text = Some(service);
    let drive = worker.serve(Arc::clone(fixture.client()), Some("15550002222"), &stop);
    let exercise = async {
        while session.state() != "ready" {
            tokio::task::yield_now().await;
        }
        assert!(!session.line_busy());
        let line = session.open_line().unwrap();
        assert!(session.line_busy());
        while line.state() == "connecting" {
            tokio::task::yield_now().await;
        }
        check_offer(&line, &fixture, video).await;
        while line.state() == "ready" {
            tokio::task::yield_now().await;
        }
        assert_eq!(line.state(), "dialing");
        assert!(session.open_line().is_err());
        let batch = MessageBatch::builder()
            .origin(BatchOrigin::Live)
            .messages(Arc::from([received(
                direct(),
                Message::text("while dialing"),
            )]))
            .build();
        inbox.handle_event(Arc::new(Event::Messages(batch)));
        assert_eq!(session.read_text().unwrap().unwrap().body, "while dialing");
        line.close();
        while !line.finished() {
            tokio::task::yield_now().await;
        }
        assert_eq!(line.hangup_status(), Some("sent"));
        assert_eq!(session.state(), "ready");
        let observe = fixture
            .client()
            .wait_for_sent_node(NodeFilter::tag("message"));
        let pending = session
            .send_text("+12025550123", "still here".into())
            .unwrap();
        let cancelled = session.send_text("+12025550123", "queued".into()).unwrap();
        cancelled.cancel();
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
        let result = loop {
            if let Some(result) = pending.poll() {
                break result;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(result, ("acknowledged", Some(id)));
        pending.cancel();
        let next_line = session.open_line().unwrap();
        next_line.close();
        while !next_line.finished() {
            tokio::task::yield_now().await;
        }
        session.close();
    };
    timeout(
        Duration::from_secs(5),
        Box::pin(async {
            let (done, ()) = tokio::join!(drive, exercise);
            done.unwrap();
        }),
    )
    .await?;
    let sent = fixture.outgoing_stanzas()?;
    assert_eq!(
        sent.iter().filter(|stanza| stanza.tag == "message").count(),
        1
    );
    fixture.shutdown().await?;
    Ok(())
}
