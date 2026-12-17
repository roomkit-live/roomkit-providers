//! The session and capture cases from Python's `test_video_local.py`, without hardware.
mod detection;
mod lifecycle;

use roomkit::{
    AttachChannelOptions, CreateRoomOptions, RoomKit, RoomKitOptions, VideoChannel,
    VideoChannelOptions,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    video::{
        VideoBackend, VideoCapability, VideoJoinOptions, VideoSession, VideoSessionOptions,
        VideoSessionState,
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{mpsc, oneshot};

use super::{LocalVideoBackend, LocalVideoOptions, device::Rgb};

fn python_webcam() -> serde_json::Value {
    let mut fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/python_webcam.json")).unwrap();
    fixture["webcam"].take()
}

fn pixel() -> Rgb {
    Rgb {
        data: vec![11, 22, 33],
        width: 1,
        height: 1,
    }
}

fn backend() -> LocalVideoBackend {
    let mut camera = LocalVideoBackend::new(LocalVideoOptions::default()).unwrap();
    camera.open = Arc::new(|_, _| Ok(Box::new(|| Ok(pixel()))));
    camera
}

async fn connect(camera: &LocalVideoBackend, room: &str) -> Arc<VideoSession> {
    let mut attrs = Metadata::new();
    attrs.insert("label".into(), "desk".into());
    camera
        .connect(
            &RoomId::new(room).unwrap(),
            &ParticipantId::new("alice").unwrap(),
            &ChannelId::new("camera").unwrap(),
            Some(attrs),
        )
        .await
        .unwrap()
}

#[test]
fn invalid_capture_modes_are_rejected_before_open() {
    let mode = LocalVideoOptions::default();
    for invalid in [
        LocalVideoOptions { width: 0, ..mode },
        LocalVideoOptions { height: 0, ..mode },
        LocalVideoOptions { fps: 0, ..mode },
    ] {
        assert!(LocalVideoBackend::new(invalid).is_err());
    }
}

#[tokio::test]
async fn connect_does_not_open_a_camera_and_preserves_session_metadata() {
    let mut camera = backend();
    camera.open = Arc::new(|_, _| panic!("connecting must not access hardware"));
    assert_eq!(camera.capabilities(), VideoCapability::NONE);
    let first = connect(&camera, "one").await;
    let second = connect(&camera, "two").await;
    assert_ne!(first.id, second.id);
    assert_eq!(
        serde_json::json!(first.metadata),
        python_webcam()["metadata"]
    );
    assert_eq!(camera.list_sessions(&first.room_id).len(), 1);
    assert!(Arc::ptr_eq(
        &camera.get_video_session(&first.id).unwrap(),
        &first
    ));
    camera.disconnect(&first).await.unwrap();
    assert_eq!(
        serde_json::json!(*first.state.borrow()),
        python_webcam()["disconnected"]
    );
    assert!(camera.start_capture(&first).await.is_err());
    assert_eq!(*second.state.borrow(), VideoSessionState::Active);
    camera.close().await.unwrap();
    assert!(camera.get_session(&second.id).is_none());
}

#[tokio::test]
async fn repeated_start_is_idempotent_and_resume_preserves_the_session_clock() {
    let camera = backend();
    let session = connect(&camera, "room").await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ready = tx.clone();
    camera.on_session_ready(Arc::new(move |s| ready.send((s, None)).unwrap()));
    camera.on_video_received(Arc::new(move |s, frame| tx.send((s, Some(frame))).unwrap()));

    camera.start_capture(&session).await.unwrap();
    camera.start_capture(&session).await.unwrap();
    let (source, first) = rx.recv().await.unwrap();
    assert!(Arc::ptr_eq(&source, &session));
    assert!(first.is_none());
    let expected = python_webcam();
    let mut timestamp = 0.0;
    for sequence in 0..2 {
        let (source, frame) = rx.recv().await.unwrap();
        let frame = frame.unwrap();
        assert!(Arc::ptr_eq(&source, &session));
        if sequence == 0 {
            assert_eq!(
                serde_json::json!({
                    "codec": frame.codec, "data": frame.data.as_ref(),
                    "width": frame.width, "height": frame.height,
                    "sequence": frame.sequence, "keyframe": frame.keyframe,
                }),
                expected["first_frame"]
            );
        }
        assert_eq!(frame.sequence, sequence);
        assert_eq!(frame.keyframe, sequence == 0);
        assert!(frame.timestamp_ms.unwrap() >= timestamp);
        timestamp = frame.timestamp_ms.unwrap();
    }
    camera.stop_capture(&session).await.unwrap();
    let mut ready_count = 1;
    let mut last_sequence = 1;
    while let Ok((_, message)) = rx.try_recv() {
        if let Some(frame) = message {
            timestamp = frame.timestamp_ms.unwrap();
            last_sequence = frame.sequence;
        } else {
            ready_count += 1;
        }
    }
    assert_eq!(expected["ready_count"], ready_count);
    camera.start_capture(&session).await.unwrap();
    assert!(rx.recv().await.unwrap().1.is_none());
    let resumed = rx.recv().await.unwrap().1.unwrap();
    assert_eq!(
        serde_json::json!({
            "sequence_step": resumed.sequence - last_sequence,
            "timestamp_advanced": resumed.timestamp_ms.unwrap() > timestamp,
            "keyframe": resumed.keyframe,
        }),
        expected["resume"]
    );
    camera.close().await.unwrap();
}

#[tokio::test]
async fn a_foreign_connection_with_the_same_id_cannot_control_the_device() {
    let camera = backend();
    let original = connect(&camera, "room").await;
    let foreign = VideoSession::new(
        original.id.clone(),
        original.room_id.clone(),
        original.participant_id.clone(),
        original.channel_id.clone(),
        VideoSessionOptions::default(),
    );
    assert!(camera.start_capture(&foreign).await.is_err());
    camera.start_capture(&original).await.unwrap();
    camera.disconnect(&foreign).await.unwrap();
    assert_eq!(*original.state.borrow(), VideoSessionState::Active);
    camera.disconnect(&original).await.unwrap();
    assert_eq!(*original.state.borrow(), VideoSessionState::Ended);
}

#[tokio::test]
async fn a_failed_open_never_announces_readiness_and_can_be_retried() {
    let mut camera = backend();
    let session = connect(&camera, "room").await;
    let starts = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&starts);
    camera.on_session_ready(Arc::new(move |_| {
        observed.fetch_add(1, Ordering::Relaxed);
    }));
    camera.open = Arc::new(|_, _| Err("device busy".into()));
    assert!(camera.start_capture(&session).await.is_err());
    assert_eq!(starts.load(Ordering::Relaxed), 0);
    camera.open = Arc::new(|_, _| Ok(Box::new(|| Ok(pixel()))));
    camera.start_capture(&session).await.unwrap();
    assert_eq!(starts.load(Ordering::Relaxed), 1);
    camera.close().await.unwrap();
}

#[tokio::test]
async fn invalid_rgb_ends_the_connection_without_delivering_a_broken_frame() {
    let mut camera = backend();
    let session = connect(&camera, "room").await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    camera.open = Arc::new(|_, _| {
        Ok(Box::new(|| {
            Ok(Rgb {
                width: 2,
                ..pixel()
            })
        }))
    });
    camera.on_video_received(Arc::new(|_, _| panic!("malformed frame delivered")));
    camera.on_client_disconnected(Arc::new(move |s| tx.send(s).unwrap()));
    camera.start_capture(&session).await.unwrap();
    assert!(Arc::ptr_eq(&session, &rx.recv().await.unwrap()));
    assert_eq!(
        serde_json::json!(*session.state.borrow()),
        python_webcam()["read_failure"]
    );
    assert!(camera.list_sessions(&session.room_id).is_empty());
    assert!(camera.start_capture(&session).await.is_err());
    camera.close().await.unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_frame_reaches_a_joined_channel_and_leave_releases_the_camera() {
    let kit = RoomKit::new(RoomKitOptions::default());
    let mut camera = backend();
    let (opened, mut probe) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, _| {
        let held = Arc::new(());
        opened.send(Arc::downgrade(&held)).unwrap();
        Ok(Box::new(move || {
            let _ = &held;
            Ok(pixel())
        }))
    });
    let camera = Arc::new(camera);
    let id = ChannelId::new("camera").unwrap();
    let channel = VideoChannel::new(
        id.clone(),
        Arc::<LocalVideoBackend>::clone(&camera),
        VideoChannelOptions::default(),
    );
    let (tx, mut frames) = mpsc::unbounded_channel();
    channel.add_media_tap(Arc::new(move |s, frame| tx.send((s, frame)).unwrap()));
    kit.register_channel(channel).unwrap();
    let room = kit.create_room(CreateRoomOptions::default()).await.unwrap();
    kit.attach_channel(&room.id, &id, AttachChannelOptions::default())
        .await
        .unwrap();
    let session = kit
        .join(&room.id, &id, VideoJoinOptions::default())
        .await
        .unwrap();
    camera.start_capture(&session).await.unwrap();
    let (source, frame) = frames.recv().await.unwrap();
    assert!(Arc::ptr_eq(&session, &source));
    assert_eq!(frame.data.as_ref(), &[11, 22, 33]);
    let device = probe.recv().await.unwrap();
    assert!(device.upgrade().is_some());
    kit.leave(&session).await.unwrap();
    assert!(device.upgrade().is_none());
    assert_eq!(*session.state.borrow(), VideoSessionState::Ended);
    kit.close().await.unwrap();
}

#[tokio::test]
async fn cancelling_during_open_releases_the_device_without_starting_delivery() {
    let mut camera = backend();
    let session = connect(&camera, "room").await;
    let (opening, mut entered) = mpsc::unbounded_channel();
    let (released, mut closed) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, _| {
        let (resume, wait) = std::sync::mpsc::channel();
        opening.send(resume).unwrap();
        wait.recv().unwrap();
        let (held, dropped) = oneshot::channel::<()>();
        released.send(dropped).unwrap();
        Ok(Box::new(move || {
            let _ = &held;
            panic!("unexpected read")
        }))
    });
    camera.on_session_ready(Arc::new(|_| panic!("cancelled session became ready")));
    let camera = Arc::new(camera);
    let start = Arc::clone(&camera);
    let pending = tokio::spawn(async move { start.start_capture(&session).await });
    let resume = entered.recv().await.unwrap();
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    resume.send(()).unwrap();
    assert!(closed.recv().await.unwrap().await.is_err());
    camera.close().await.unwrap();
}

#[tokio::test]
async fn an_interrupted_stop_cannot_leave_a_false_running_capture() {
    let mut camera = backend();
    let (tx, mut waiting) = mpsc::unbounded_channel();
    camera.open = Arc::new(move |_, _| {
        let (resume, release) = std::sync::mpsc::channel();
        let mut opened = Some((tx.clone(), resume));
        Ok(Box::new(move || {
            if let Some((notify, signal)) = opened.take() {
                notify.send(signal).unwrap();
                release.recv().unwrap();
            }
            Ok(pixel())
        }))
    });
    let starts = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&starts);
    camera.on_session_ready(Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
    }));
    let session = connect(&camera, "room").await;
    camera.start_capture(&session).await.unwrap();
    let resume = waiting.recv().await.unwrap();
    tokio::select! {
        biased;
        result = camera.stop_capture(&session) => panic!("worker still holds the device: {result:?}"),
        () = std::future::ready(()) => {}
    }
    resume.send(()).unwrap();
    camera.start_capture(&session).await.unwrap();
    assert_eq!(starts.load(Ordering::Relaxed), 2);
    waiting.recv().await.unwrap().send(()).unwrap();
    camera.close().await.unwrap();
}
