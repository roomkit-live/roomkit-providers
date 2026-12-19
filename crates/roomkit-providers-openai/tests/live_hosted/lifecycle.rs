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
        Box::pin(async move {
            provider.disconnect(&s).await?;
            assert_eq!(s.state(), VoiceSessionState::Ended);
            Ok(())
        })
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spontaneous_close_marks_the_session_ended_only_at_the_terminal_callback() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_secs(1)).await;
    let (observations, mut received) = tokio::sync::mpsc::unbounded_channel();
    provider.on_error(Arc::new(move |session, code, _| {
        observations.send((code, session.state())).unwrap();
    }));
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        started(&mut socket, "cut").await;
        send(
            &mut socket,
            json!({"type":"error","error":{"code":"recoverable"}}),
        )
        .await;
        send(
            &mut socket,
            json!({"type":"session.closed","reason":"time_limit"}),
        )
        .await;
        assert!(socket.next().await.unwrap().unwrap().is_close());
        socket.flush().await.unwrap();
    });
    let session = session();
    provider
        .connect(Arc::clone(&session), &options())
        .await
        .unwrap();
    assert_eq!(
        received.recv().await.unwrap(),
        ("recoverable".into(), VoiceSessionState::Active)
    );
    assert_eq!(
        timeout(Duration::from_secs(1), received.recv())
            .await
            .unwrap()
            .unwrap(),
        ("connection_closed".into(), VoiceSessionState::Ended)
    );
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_callbacks_can_both_close_the_provider_without_joining_each_other() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_secs(1)).await;
    let provider = Arc::new(provider);
    let weak = Arc::downgrade(&provider);
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let (done, mut finished) = tokio::sync::mpsc::unbounded_channel();
    provider.on_speech_start(Arc::new(move |session| {
        let (provider, gate, done) = (weak.upgrade().unwrap(), Arc::clone(&gate), done.clone());
        Box::pin(async move {
            gate.wait().await;
            provider.close().await?;
            assert_eq!(session.state(), VoiceSessionState::Ended);
            done.send(())?;
            Ok(())
        })
    }));
    let server = tokio::spawn(async move {
        let (mut first, _) = accept(&listener).await;
        started(&mut first, "one").await;
        let (mut second, _) = accept(&listener).await;
        started(&mut second, "two").await;
        let event = json!({"type":"session.input_transcript.delta","delta":"hi"});
        send(&mut first, event.clone()).await;
        send(&mut second, event).await;
        tokio::join!(close(&mut first), close(&mut second));
    });
    let first = session();
    let mut second = session();
    Arc::get_mut(&mut second).unwrap().id = "second".into();
    provider.connect(first, &options()).await.unwrap();
    provider.connect(second, &options()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        finished.recv().await.unwrap();
        finished.recv().await.unwrap();
    })
    .await
    .unwrap();
    server.await.unwrap();
    provider.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_callback_does_not_block_a_reconnect_on_another_worker() {
    let (listener, provider) = setup(Duration::from_secs(1), Duration::from_secs(1)).await;
    let provider = Arc::new(provider);
    let weak = Arc::downgrade(&provider);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider.on_error(Arc::new(move |s, _, _| {
        let provider = weak.upgrade().unwrap();
        s.renegotiate();
        let (ready, result) = std::sync::mpsc::channel();
        tokio::task::block_in_place(|| {
            tokio::spawn(async move {
                let _sent = ready.send(provider.connect(s, &options()).await);
            });
            tx.send(result.recv_timeout(Duration::from_secs(2)))
                .unwrap();
        });
    }));
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        started(&mut socket, "first").await;
        send(
            &mut socket,
            json!({"type":"session.closed","reason":"time_limit"}),
        )
        .await;
        assert!(socket.next().await.unwrap().unwrap().is_close());
        socket.flush().await.unwrap();
        let (mut socket, _) = accept(&listener).await;
        started(&mut socket, "second").await;
        close(&mut socket).await;
    });
    let s = session();
    provider.connect(Arc::clone(&s), &options()).await.unwrap();
    timeout(Duration::from_secs(4), rx.recv())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(s.state(), VoiceSessionState::Active);
    provider.disconnect(&s).await.unwrap();
    server.await.unwrap();
}
