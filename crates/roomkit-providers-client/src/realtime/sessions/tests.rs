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

    fn receive(&mut self, _: &VoiceSession, _: Message) -> Result<Vec<Event>> {
        Err("invalid event".into())
    }

    fn write(&mut self, _: &mut Socket, (): ()) -> impl Future<Output = Result<()>> {
        std::future::ready(Ok(()))
    }
}

async fn check_cut(frames: Vec<Frame>, retry: bool) {
    let peer = WebSocketPeer::serving(frames).await;
    let url = peer.url();
    let open = async move { Ok((dial_with_header(&url, None, "test").await?, None)) };
    let session = VoiceSession::new(
        "test".into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("caller").unwrap(),
        ChannelId::new("voice").unwrap(),
        VoiceSessionOptions::default(),
    );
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
        .start(Arc::new(session), (), callbacks, open, Probe { retry })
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
