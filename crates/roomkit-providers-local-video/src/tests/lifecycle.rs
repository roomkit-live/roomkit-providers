use super::*;

#[tokio::test]
async fn cancelling_disconnect_during_read_still_ends_the_session() {
    let mut camera = backend();
    let (tx, mut waiting) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_| {
        let tx = tx.clone();
        Ok(Box::new(move || {
            let (resume, release) = std::sync::mpsc::channel();
            tx.send(resume).unwrap();
            release.recv().unwrap();
            Ok(pixel())
        }))
    });
    let session = connect(&camera, "room").await;
    camera.start_capture(&session).await.unwrap();
    let resume = waiting.recv().await.unwrap();
    tokio::select! {
        biased;
        result = camera.disconnect(&session) => panic!("device is still held: {result:?}"),
        () = std::future::ready(()) => {}
    }
    resume.send(()).unwrap();
    camera.stop_capture(&session).await.unwrap();
    assert_eq!(*session.state.borrow(), VideoSessionState::Ended);
    assert!(camera.start_capture(&session).await.is_err());
}

#[tokio::test]
async fn a_blocked_open_cannot_hold_up_other_sessions_or_outlive_leave() {
    let mut camera = backend();
    let (tx, mut waiting) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_| {
        let (resume, release) = std::sync::mpsc::channel();
        tx.send(resume).unwrap();
        release.recv().unwrap();
        Ok(Box::new(|| Ok(pixel())))
    });
    let (ready, mut started) = mpsc::unbounded_channel();
    camera.on_session_ready(Arc::new(move |s| ready.send(s).unwrap()));
    let camera = Arc::new(camera);
    let session = connect(&camera, "room").await;
    let other = connect(&camera, "other").await;
    let task = Arc::clone(&camera);
    let original = Arc::clone(&session);
    let pending = tokio::spawn(async move { task.start_capture(&original).await });
    let resume = waiting.recv().await.unwrap();
    tokio::select! {
        biased;
        result = camera.disconnect(&other) => result.unwrap(),
        () = std::future::ready(()) => panic!("unrelated disconnect blocked"),
    }
    tokio::select! {
        biased;
        result = camera.disconnect(&session) => panic!("device is still opening: {result:?}"),
        () = std::future::ready(()) => {}
    }
    resume.send(()).unwrap();
    assert!(pending.await.unwrap().is_err());
    camera.close().await.unwrap();
    assert!(started.try_recv().is_err());
}

#[tokio::test]
async fn a_worker_panic_is_reported_instead_of_claiming_capture_is_running() {
    let camera = backend();
    let session = connect(&camera, "room").await;
    let (tx, mut finished) = mpsc::unbounded_channel();
    camera.on_video_received(Arc::new(move |_, _| {
        let (guard, on_exit) = oneshot::channel::<()>();
        tx.send(on_exit).unwrap();
        let _guard = guard;
        panic!("simulated application callback failure")
    }));
    camera.start_capture(&session).await.unwrap();
    assert!(finished.recv().await.unwrap().await.is_err());
    // A thread may still be unwinding until stop observes its completion.
    assert!(camera.stop_capture(&session).await.is_err());
    camera.close().await.unwrap();
}
