//! Exercise the same device callbacks as CPAL without opening the user's devices.
use super::*;
use bytes::Bytes;
use roomkit::model::{ChannelId, ParticipantId, RoomId};
use roomkit_realtime::{
    MockRealtimeProvider, RealtimeVoiceChannel, RealtimeVoiceChannelOptions, StartSessionOptions,
};
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};

pub(super) fn mock_devices(
    options: &LocalAudioOptions,
    observers: Arc<Observers>,
) -> Result<Running, ChannelError> {
    options.validate()?;
    let (media, worker) = Media::new(
        options.input_sample_rate,
        options.output_sample_rate,
        options,
        observers,
    );
    Ok(Running {
        media,
        worker,
        streams: Vec::new(),
    })
}
fn backend() -> LocalAudioBackend {
    let mut backend = LocalAudioBackend::new(LocalAudioOptions::default()).unwrap();
    backend.open = mock_devices;
    backend
}
fn session() -> Arc<VoiceSession> {
    named_session("call")
}
pub(super) fn named_session(id: &str) -> Arc<VoiceSession> {
    Arc::new(VoiceSession::new(
        id.into(),
        RoomId::new("room").unwrap(),
        ParticipantId::new("user").unwrap(),
        ChannelId::new("voice").unwrap(),
        roomkit::voice::VoiceSessionOptions::default(),
    ))
}
pub(super) async fn attach(backend: &LocalAudioBackend, session: &Arc<VoiceSession>) -> Arc<Media> {
    backend
        .accept_shared(Arc::clone(session), Arc::new(()))
        .await
        .unwrap();
    backend.media().unwrap()
}
pub(super) async fn received<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn accept_after_disconnect_replays() {
    let backend = backend();
    let old = session();
    let prior = attach(&backend, &old).await;
    backend.disconnect(&old).await.unwrap();
    let new = session();
    let current = attach(&backend, &new).await;
    assert!(!Arc::ptr_eq(&prior, &current));
    backend.disconnect(&old).await.unwrap();
    backend
        .send_audio(&new, VoiceAudio::Bytes(Bytes::from_static(&[1, 0])))
        .await
        .unwrap();
    backend.end_of_response(&new);
    let mut out = [0; 10];
    current.render(&mut out, None);
    assert_eq!(out[0], 1);
    backend.close().await.unwrap();
}
#[tokio::test]
async fn failed_open_releases_devices_and_can_retry() {
    let mut backend = backend();
    backend.open = |_, _| Err("cannot start speaker".into());
    let session = session();
    assert!(
        backend
            .accept_shared(Arc::clone(&session), Arc::new(()))
            .await
            .is_err()
    );
    assert!(backend.media().is_none());
    backend.open = mock_devices;
    attach(&backend, &session).await;
    let (tx, mut ended) = mpsc::unbounded_channel();
    let _remove = backend.on_client_disconnected(Arc::new(move |s| {
        tx.send(s.id.clone()).unwrap();
    }));
    backend.media().unwrap().fail();
    assert_eq!(received(&mut ended).await, session.id);
    assert!(
        backend
            .accept_shared(Arc::clone(&session), Arc::new(()))
            .await
            .is_err()
    );
    backend.disconnect(&session).await.unwrap();
    attach(&backend, &session).await;
}

#[tokio::test]
async fn played_callbacks_follow_silence_priming_interrupt_and_response_end() {
    // Python: tests/test_voice_local.py::TestContinuousPlayedCallbacks
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    let (tx, mut played) = mpsc::unbounded_channel();
    let transport: &dyn VoiceBackend = &backend;
    assert!(transport.supports_playback_callback());
    let unsubscribe = transport
        .on_audio_played(Arc::new(move |_, frame| tx.send(frame.clone()).unwrap()))
        .expect("local audio registers playback observers");
    let mut block = [-1; 480];
    media.render(&mut block, None);
    backend
        .send_audio(&session, VoiceAudio::Bytes(Bytes::from_static(&[1, 0])))
        .await
        .unwrap();
    media.render(&mut block, None);
    backend.interrupt(&session);
    media.render(&mut block, None);
    for _ in 0..3 {
        let frame = received(&mut played).await;
        assert_eq!(frame.data.as_ref(), &[0; 960]);
        assert_eq!(frame.metadata["played_bytes"], 0);
    }
    backend
        .send_audio(&session, VoiceAudio::Bytes(Bytes::from_static(&[1, 0])))
        .await
        .unwrap();
    backend.end_of_response(&session);
    media.render(&mut block, None);
    let frame = received(&mut played).await;
    assert_eq!(frame.metadata["played_bytes"], 2);
    assert_eq!(frame.metadata["playback_ended"], true);
    assert_eq!(&frame.data[..2], &[1, 0]);
    assert!(frame.data[2..].iter().all(|b| *b == 0));
    backend.end_of_response(&session);
    for flag in [true, false] {
        media.render(&mut block, None);
        let frame = received(&mut played).await;
        assert_eq!(frame.metadata["playback_ended"], flag);
        assert_eq!(frame.metadata["reference_continues"], true);
    }
    unsubscribe();
}

#[tokio::test]
async fn capture_respects_explicit_mute_gate_and_playback() {
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    let (tx, mut captured) = mpsc::unbounded_channel();
    let _remove = backend.on_audio_received(Arc::new(move |_, bytes| {
        let tx = tx.clone();
        Box::pin(async move {
            tx.send(bytes)?;
            Ok(())
        })
    }));
    let muted = Bytes::from_static(b"xx");
    let audible = Bytes::from_static(b"ok");
    backend.set_input_muted(&session, true);
    media.capture(muted.clone(), None);
    backend.set_input_muted(&session, false);
    backend.set_input_gated(&session, true);
    media.capture(muted.clone(), None);
    backend.set_input_gated(&session, false);
    backend
        .send_audio(&session, VoiceAudio::Bytes(muted.clone()))
        .await
        .unwrap();
    media.capture(muted, None);
    backend.interrupt(&session);
    media.capture(audible.clone(), None);
    assert_eq!(received(&mut captured).await, audible);
}

#[tokio::test]
async fn two_pcm_exchanges_share_one_session_and_close_both_devices() {
    let mut transport = backend();
    transport.options.rt_prebuffer_ms = 0;
    transport.options.input_sample_rate = 24_000;
    transport.options.mute_mic_during_playback = false;
    let transport = Arc::new(transport);
    let provider = Arc::new(MockRealtimeProvider::default());
    let channel = RealtimeVoiceChannel::new(
        ChannelId::new("voice").unwrap(),
        Arc::<MockRealtimeProvider>::clone(&provider),
        Arc::<LocalAudioBackend>::clone(&transport),
        RealtimeVoiceChannelOptions {
            input_sample_rate: 24_000,
            ..Default::default()
        },
    )
    .unwrap();
    let session = channel
        .start_session(
            RoomId::new("room").unwrap(),
            ParticipantId::new("user").unwrap(),
            Arc::new(()),
            StartSessionOptions::default(),
        )
        .await
        .unwrap();
    let media = transport.media().unwrap();
    for (turn, marker) in [291_i16, -1110].into_iter().enumerate() {
        let pcm = Bytes::from(marker.to_le_bytes().repeat(480));
        media.capture(pcm.clone(), None);
        timeout(Duration::from_secs(2), async {
            while provider.sent_audio().len() <= turn {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            provider.sent_audio()[turn],
            (session.id.clone(), pcm.clone())
        );
        provider.simulate_audio(&session, pcm).await.unwrap();
        channel.drain_media(&session).await;
        let mut reply = [0; 480];
        media.render(&mut reply, None);
        assert_eq!(reply, [marker; 480]);
    }
    channel.end_session(&session).await;
    channel.close().await;
    assert!(transport.media().is_none());
}

#[tokio::test]
async fn detaching_either_listener_removes_only_its_own_queued_response() {
    for detach_writer in [false, true] {
        let backend = backend();
        let first = named_session("first");
        let second = named_session("second");
        let media = attach(&backend, &first).await;
        attach(&backend, &second).await;
        backend
            .send_audio(&second, VoiceAudio::Bytes(Bytes::from_static(&[7, 0])))
            .await
            .unwrap();
        backend.end_of_response(&second);
        assert!(!backend.is_playing(&first));
        backend
            .disconnect(if detach_writer { &second } else { &first })
            .await
            .unwrap();
        let mut output = [-1; 2];
        media.render(&mut output, None);
        assert_eq!(output, if detach_writer { [0, 0] } else { [7, 0] });
        backend.close().await.unwrap();
    }
}
#[test]
fn prebuffer_must_fit_in_the_speaker_queue() {
    let mut options = LocalAudioOptions {
        rt_prebuffer_ms: 30_000,
        ..Default::default()
    };
    assert!(options.validate().is_ok());
    options.rt_prebuffer_ms += 1;
    assert!(options.validate().is_err());
}

#[path = "tests/shared_capture.rs"]
mod shared_capture;

mod streamed_audio;

mod audio_focus;
