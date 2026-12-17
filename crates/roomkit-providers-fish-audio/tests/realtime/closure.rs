use super::{Client, Frame, Server, WebSocketPeer, next, provider, session, update};
use roomkit::voice::VoiceSessionState;
use roomkit_providers_client::harness::websocket::Close;
use roomkit_realtime::{ConnectOptions, RealtimeVoiceProvider};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};

async fn close_after_audio(queued: usize) -> WebSocketPeer {
    let mut frames = vec![
        Server(json!({"type":"session.created","session":{"id":"s1"}})),
        Client(update(true)),
        Server(json!({"type":"session.updated"})),
        Server(json!({
            "type": "response.output_item.done",
            "item": {"type": "function_call", "name": "lookup", "call_id": "t",
                     "status": "completed", "arguments": "{}"}
        })),
    ];
    // Fish cancels the unanswered tool on disconnect. The cancellation may
    // have to wait for a slot in the same queue as these audio events.
    for _ in 0..queued {
        frames.push(Server(
            json!({"type":"response.output_audio.delta","delta":"AQACAA=="}),
        ));
    }
    frames.push(Frame::ServerClose(Close {
        code: 1000,
        reason: String::new(),
    }));
    WebSocketPeer::serving(frames).await
}

async fn close_during_blocked_tool(queued: usize) {
    let peer = close_after_audio(queued).await;
    let p = provider(peer.url());
    let (entered, mut calls) = mpsc::unbounded_channel();
    p.on_tool_call(Arc::new(move |_, _, _, _| {
        entered.send(()).unwrap();
        Box::pin(std::future::pending())
    }));
    let (errors, mut rx) = mpsc::unbounded_channel();
    p.on_error(Arc::new(move |_, code, _| {
        errors.send(code).unwrap();
    }));
    let s = session();
    p.connect(Arc::clone(&s), &ConnectOptions::default())
        .await
        .unwrap();
    next(&mut calls).await;
    peer.finish().await.unwrap();
    // Only the callback deadline remains. No real socket I/O needs the clock.
    tokio::time::pause();
    let error = timeout(Duration::from_secs(7), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(error, "connection_closed");
    assert_eq!(s.state(), VoiceSessionState::Ended);
    p.close().await.unwrap();
}

#[tokio::test]
async fn remote_close_bounds_a_blocked_tool_with_one_slot_left() {
    close_during_blocked_tool(127).await;
}

#[tokio::test]
async fn remote_close_bounds_a_blocked_tool_with_a_full_queue() {
    close_during_blocked_tool(128).await;
}

#[tokio::test]
async fn resumed_tool_drains_audio_and_one_cancellation_before_the_error() {
    let peer = close_after_audio(128).await;
    let p = provider(peer.url());
    let resume = Arc::new(Notify::new());
    let gate = Arc::clone(&resume);
    p.on_tool_call(Arc::new(move |_, _, _, _| {
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            gate.notified().await;
            Ok(())
        })
    }));
    let (tx, mut events) = mpsc::unbounded_channel();
    let audio = tx.clone();
    p.on_audio(Arc::new(move |_, _| {
        audio.send(json!("audio")).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let cancelled = tx.clone();
    p.on_tool_call_cancelled(Arc::new(move |_, ids| {
        cancelled.send(json!(ids)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    p.on_error(Arc::new(move |_, code, _| tx.send(json!(code)).unwrap()));
    p.connect(session(), &ConnectOptions::default())
        .await
        .unwrap();
    peer.finish().await.unwrap();
    resume.notify_one();
    for _ in 0..128 {
        assert_eq!(next(&mut events).await, json!("audio"));
    }
    assert_eq!(next(&mut events).await, json!(["t"]));
    assert_eq!(next(&mut events).await, json!("connection_closed"));
    p.close().await.unwrap();
}
