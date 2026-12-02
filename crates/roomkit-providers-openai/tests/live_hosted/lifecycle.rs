use super::{options, server::*, session};
use futures_util::{SinkExt, StreamExt};
use roomkit::voice::VoiceSessionState;
use roomkit_realtime::{InjectTextOptions, InjectionStatus, RealtimeVoiceProvider};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};

#[tokio::test]
async fn setup_is_retryable_and_close_suppresses_only_late_errors() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_secs(2)).await;
    let session = session();
    let (opening, opened) = oneshot::channel();
    let (go, started_signal) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        opening.send(()).unwrap();
        started_signal.await.unwrap();
        started(&mut socket, "p-1").await;
        send(
            &mut socket,
            json!({"type":"error","error":{"code":"early","message":"problem","param":"voice"}}),
        )
        .await;
        assert_eq!(read(&mut socket).await, json!({"type":"session.close"}));
        send(
            &mut socket,
            json!({"type":"error","error":{"code":"late","message":"stop"}}),
        )
        .await;
        send(
            &mut socket,
            json!({"type":"session.closed","usage":{"seconds":3.25}}),
        )
        .await;
        assert!(socket.next().await.unwrap().unwrap().is_close());
        // The provider must finish once the protocol acknowledges session.close.
        tokio::time::sleep(Duration::from_secs(2)).await;
    });
    let (errors, mut records) = tokio::sync::mpsc::unbounded_channel();
    provider.on_error(Arc::new(move |_, code, message| {
        errors.send((code, message)).unwrap();
    }));
    let options = options();
    let opening = provider.connect(Arc::clone(&session), &options);
    let checks = async {
        opened.await.unwrap();
        let r = provider
            .inject_text(&session, "hello", &InjectTextOptions::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.status, InjectionStatus::NotSent);
        assert!(r.retryable);
        go.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(opening, checks);
    result.unwrap();
    assert_eq!(
        records.recv().await.unwrap(),
        ("early".into(), "problem (param: voice)".into())
    );
    timeout(Duration::from_secs(1), provider.disconnect(&session))
        .await
        .unwrap()
        .unwrap();
    assert!(records.try_recv().is_err());
    assert_eq!(session.last_usage()["live_seconds"], 3.25);
    assert_eq!(session.state(), VoiceSessionState::Ended);
    provider
        .send_audio(&session, vec![1, 2].into())
        .await
        .unwrap();
    let r = provider
        .inject_text(&session, "retry", &InjectTextOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.status, InjectionStatus::NotSent);
    assert!(r.retryable);
    server.abort();
}
#[tokio::test]
async fn unacknowledged_close_waits_for_the_peer_and_releases_the_socket() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_millis(10)).await;
    let (closing, close_frame) = oneshot::channel();
    let (release, wait) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        started(&mut socket, "p-2").await;
        assert_eq!(read(&mut socket).await["type"], "session.close");
        assert!(socket.next().await.unwrap().unwrap().is_close());
        closing.send(()).unwrap();
        wait.await.unwrap();
        socket.flush().await.unwrap();
    });
    let session = session();
    provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap();
    let disconnect = provider.disconnect(&session);
    tokio::pin!(disconnect);
    tokio::select! {()=async{close_frame.await.unwrap();}=>{},result=&mut disconnect=>panic!("early socket release: {result:?}")}
    release.send(()).unwrap();
    timeout(Duration::from_secs(1), disconnect)
        .await
        .unwrap()
        .unwrap();
    server.await.unwrap();
    assert_eq!(session.state(), VoiceSessionState::Ended);
}

#[tokio::test]
async fn callback_can_end_the_call_and_outstanding_calls_are_abandoned() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_secs(1)).await;
    let provider = Arc::new(provider);
    let weak = Arc::downgrade(&provider);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider.on_tool_call(Arc::new(move |s, _, _, _| {
        let provider = weak.upgrade().unwrap();
        Box::pin(async move { provider.disconnect(&s).await })
    }));
    provider.on_tool_call_cancelled(Arc::new(move |_, ids| {
        tx.send(ids).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        started(&mut socket, "p-3").await;
        send(&mut socket,json!({"type":"response.event","event":{"type":"response.output_item.done","item":{"type":"function_call","name":"lookup","call_id":"pending","arguments":"{}"}}})).await;
        close(&mut socket).await;
    });
    let session = session();
    provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap(),
        ["pending"]
    );
    server.await.unwrap();
}
