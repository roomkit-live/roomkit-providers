use super::*;

#[tokio::test]
async fn cancelling_disconnect_during_read_still_ends_the_session() {
    let mut camera = backend();
    let (tx, mut waiting) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, _| {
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
async fn close_retries_a_cancelled_wait_for_the_reader() {
    let mut camera = backend();
    let (tx, mut waiting) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, _| {
        let tx = tx.clone();
        Ok(Box::new(move || {
            let (resume, release) = std::sync::mpsc::channel();
            tx.send(resume).unwrap();
            let _ = release.recv();
            Ok(pixel())
        }))
    });
    let session = connect(&camera, "room").await;
    camera.start_capture(&session).await.unwrap();
    let resume = waiting.recv().await.unwrap();
    for _ in 0..2 {
        tokio::select! {
            biased;
            result = camera.close() => panic!("device is still held: {result:?}"),
            () = std::future::ready(()) => {}
        }
    }
    resume.send(()).unwrap();
    camera.close().await.unwrap();
    assert!(camera.get_session(&session.id).is_none());
}

#[tokio::test]
async fn a_blocked_open_cannot_hold_up_other_sessions_or_outlive_leave() {
    let mut camera = backend();
    let (tx, mut waiting) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, _| {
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
async fn late_permission_cannot_open_the_camera_after_disconnect() {
    let mut camera = backend();
    let (prompt, mut prompts) = mpsc::unbounded_channel();
    let (admitted, mut opened) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, cancelled| {
        let (grant, permission) = std::sync::mpsc::channel();
        prompt.send(grant).unwrap();
        crate::device::wait_for_permission(&permission, cancelled)?;
        admitted.send(()).unwrap();
        Ok(Box::new(|| Ok(pixel())))
    });
    let camera = Arc::new(camera);
    let session = connect(&camera, "room").await;
    let task = Arc::clone(&camera);
    let original = Arc::clone(&session);
    let pending = tokio::spawn(async move { task.start_capture(&original).await });
    let grant = prompts.recv().await.unwrap();
    camera.disconnect(&session).await.unwrap();
    assert!(pending.await.unwrap().is_err());
    assert!(grant.send(true).is_err());
    assert!(opened.try_recv().is_err());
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
