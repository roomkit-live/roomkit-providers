//! A protocol that exposes every cut, even if a provider normally drains a set.
use super::{Callbacks, Protocol, Result, Sessions, Socket};
use crate::{
    harness::websocket::{Close, Frame, WebSocketPeer},
    realtime::{Event, Reopening, dial_with_header},
};
use roomkit::{
    model::{ChannelId, ParticipantId, RoomId},
    voice::{VoiceSession, VoiceSessionOptions},
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};
use tokio_tungstenite::tungstenite::Message;

struct Probe {
    retry: bool,
}

impl Protocol for Probe {
    type Action = ();

    fn cut(&mut self) -> Vec<Event> {
        vec![Event::Cancelled(vec!["tool".into()])]
    }

    fn reopen(&mut self, _: Option<u16>) -> Option<Reopening> {
        if std::mem::take(&mut self.retry) {
            Some(Box::pin(async { Err("reconnect failed".into()) }))
        } else {
            None
        }
    }

    fn receive(&mut self, _: &VoiceSession, message: Message) -> Result<Vec<Event>> {
        if message == Message::text("130") {
            // One in dispatch, 128 in the queue and one waiting for a slot.
            return Ok((0..130)
                .map(|_| Event::Cancelled(vec!["tool".into()]))
                .collect());
        }
        Err("invalid event".into())
    }

    fn write(&mut self, _: &mut Socket, (): ()) -> impl Future<Output = Result<()>> {
        std::future::ready(Ok(()))
    }
}

fn test_session() -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        "test".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("caller").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    ))
}

async fn check_cut(frames: Vec<Frame>, retry: bool) {
    let peer = WebSocketPeer::serving(frames).await;
    let url = peer.url();
    let open = async move { Ok((dial_with_header(&url, None, "test").await?, None)) };
    let session = test_session();
    let sessions = Sessions::default();
    let callbacks = Arc::new(Callbacks::default());
    let (tx, mut events) = mpsc::unbounded_channel();
    let cancelled = tx.clone();
    callbacks
        .tool_call_cancelled
        .lock()
        .unwrap()
        .push(Arc::new(move |_, ids| {
            cancelled.send(ids).unwrap();
            Box::pin(async { Ok(()) })
        }));
    callbacks
        .error
        .lock()
        .unwrap()
        .push(Arc::new(move |_, code, _| {
            tx.send(vec![code]).unwrap();
        }));
    sessions
        .start(session, (), callbacks, open, Probe { retry })
        .await
        .unwrap();
    for expected in ["tool", "connection_closed"] {
        let event = timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event, [expected]);
    }
    peer.finish().await.unwrap();
    sessions.close().await;
}

fn remote_close() -> Frame {
    Frame::ServerClose(Close {
        code: 1000,
        reason: String::new(),
    })
}

#[tokio::test]
async fn one_cancellation_before_terminal_error_on_remote_close() {
    check_cut(vec![remote_close()], false).await;
}

#[tokio::test]
async fn failed_reopen_does_not_cancel_the_same_tool_again() {
    check_cut(vec![remote_close()], true).await;
}

#[tokio::test]
async fn invalid_frame_still_cancels_pending_tools() {
    check_cut(
        vec![
            Frame::Server(serde_json::json!({})),
            Frame::ClientClose(None),
        ],
        false,
    )
    .await;
}

#[tokio::test]
async fn blocked_dispatch_cannot_hide_a_close_forever_even_with_command_traffic() {
    let peer =
        WebSocketPeer::serving(vec![Frame::Server(serde_json::json!(130)), remote_close()]).await;
    let url = peer.url();
    let open = async move { Ok((dial_with_header(&url, None, "test").await?, None)) };
    let session = test_session();
    let sessions = Sessions::default();
    let callbacks = Arc::new(Callbacks::default());
    let (tx, mut started) = mpsc::unbounded_channel();
    callbacks
        .tool_call_cancelled
        .lock()
        .unwrap()
        .push(Arc::new(move |_, _| {
            tx.send(()).unwrap();
            Box::pin(std::future::pending())
        }));
    let (tx, mut errors) = mpsc::unbounded_channel();
    callbacks
        .error
        .lock()
        .unwrap()
        .push(Arc::new(move |_, code, message| {
            tx.send((code, message)).unwrap();
        }));
    sessions
        .start(
            Arc::clone(&session),
            (),
            callbacks,
            open,
            Probe { retry: false },
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(3), started.recv())
        .await
        .unwrap()
        .unwrap();
    let connection = sessions.get(&session).unwrap();
    tokio::time::pause();
    // Outbound calls keep working, but cannot mask the lack of progress.
    for _ in 0..3 {
        tokio::time::advance(Duration::from_secs(5)).await;
        connection.command(()).await.unwrap();
    }
    let (code, message) = timeout(Duration::from_secs(12), errors.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(code, "connection_closed");
    assert!(message.contains("callback queue stalled"));
    tokio::time::resume();
    peer.finish().await.unwrap();
    sessions.close().await;
}

#[tokio::test]
async fn terminal_loss_releases_the_id_before_a_subscriber_renegotiates() {
    let peer = WebSocketPeer::serving(vec![remote_close()]).await;
    let url = peer.url();
    let open = async move { Ok((dial_with_header(&url, None, "test").await?, None)) };
    let session = test_session();
    let sessions = Arc::new(Sessions::default());
    let registry = Arc::downgrade(&sessions);
    let callbacks = Arc::new(Callbacks::default());
    let (tx, mut observed) = mpsc::unbounded_channel();
    callbacks
        .error
        .lock()
        .unwrap()
        .push(Arc::new(move |s, _, _| {
            s.renegotiate();
            tx.send(registry.upgrade().unwrap().by_id(&s.id).is_none())
                .unwrap();
        }));
    sessions
        .start(
            Arc::clone(&session),
            (),
            callbacks,
            open,
            Probe { retry: false },
        )
        .await
        .unwrap();
    let released = timeout(Duration::from_secs(3), observed.recv())
        .await
        .unwrap();
    peer.finish().await.unwrap();
    assert_eq!(released, Some(true));
    assert_eq!(
        session.state(),
        roomkit::voice::VoiceSessionState::Connecting
    );
}

#[tokio::test]
async fn reconnect_during_tool_cancellation_spares_the_replacement() {
    reconnect_while_draining(false).await;
}

#[tokio::test]
async fn closing_the_replacement_does_not_revive_the_old_loss() {
    reconnect_while_draining(true).await;
}

async fn reconnect_while_draining(close_first: bool) {
    let peer =
        WebSocketPeer::serving_sockets(vec![vec![remote_close()], vec![Frame::ClientClose(None)]])
            .await;
    let open = || {
        let url = peer.url();
        async move { Ok((dial_with_header(&url, None, "test").await?, None)) }
    };
    let session = test_session();
    let sessions = Sessions::default();
    let callbacks = Arc::new(Callbacks::default());
    let (tx, mut events) = mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let gate = Arc::clone(&release);
    let cancelled = tx.clone();
    callbacks
        .tool_call_cancelled
        .lock()
        .unwrap()
        .push(Arc::new(move |_, _| {
            cancelled.send("cancelled").unwrap();
            let gate = Arc::clone(&gate);
            Box::pin(async move {
                gate.notified().await;
                Ok(())
            })
        }));
    callbacks
        .error
        .lock()
        .unwrap()
        .push(Arc::new(move |_, _, _| {
            tx.send("lost").unwrap();
        }));
    sessions
        .start(
            Arc::clone(&session),
            (),
            callbacks,
            open(),
            Probe { retry: false },
        )
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap(),
        Some("cancelled")
    );
    sessions
        .start(
            Arc::clone(&session),
            (),
            Arc::default(),
            open(),
            Probe { retry: false },
        )
        .await
        .unwrap();
    if close_first {
        sessions.close().await;
    }
    release.notify_one();
    // The old worker owns the last senders until all callbacks have finished.
    assert_eq!(
        timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap(),
        None
    );
    if close_first {
        assert_eq!(session.state(), roomkit::voice::VoiceSessionState::Ended);
    } else {
        assert_eq!(session.state(), roomkit::voice::VoiceSessionState::Active);
        sessions.get(&session).unwrap().command(()).await.unwrap();
        sessions.close().await;
    }
    peer.finish().await.unwrap();
}

#[test]
fn an_abandoned_handshake_cannot_publish_over_another_connection() {
    let session = test_session();
    let sessions = Sessions::<(), ()>::default();
    let open = || super::Connection::new(Arc::clone(&session), (), Arc::downgrade(&sessions.0)).0;
    let old = open();
    let current = open();
    super::lock(&sessions.0).insert(session.id.clone(), Arc::clone(&current));
    current.activate(Some("new".into())).unwrap();
    assert!(old.activate(Some("old".into())).is_err());
    assert_eq!(
        super::lock(&session.provider_session_id).as_deref(),
        Some("new")
    );
    assert!(!old.end_once());
    assert_eq!(session.state(), roomkit::voice::VoiceSessionState::Active);
}
