use super::*;
use roomkit::voice::{AudioCaptureSource, CaptureOptions, MockCaptureSource};
use serde_json::json;

fn source() -> Arc<MockCaptureSource> {
    Arc::new(
        MockCaptureSource::new(CaptureOptions {
            channels: 2,
            ..CaptureOptions::default()
        })
        .unwrap(),
    )
}
fn transport(source: Arc<MockCaptureSource>) -> LocalAudioBackend {
    let mut backend =
        LocalAudioBackend::with_capture_source(LocalAudioOptions::default(), source).unwrap();
    backend.open = mock_devices;
    backend
}
fn stereo(sample: i16) -> Bytes {
    [sample.to_le_bytes(), (sample + 2).to_le_bytes()]
        .concat()
        .into()
}
#[tokio::test]
async fn long_replay_precedes_live_input_and_belongs_only_to_the_new_session() {
    let mic = source();
    mic.start().unwrap();
    let transport = transport(Arc::clone(&mic));
    let (sender, mut received_frames) = mpsc::unbounded_channel();
    let _unsubscribe = transport.on_audio_received(Arc::new(move |session, bytes| {
        sender.send((session.id.clone(), bytes)).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let first = named_session("first");
    attach(&transport, &first).await;
    mic.feed(stereo(0)).unwrap();
    received(&mut received_frames).await;
    transport.set_input_muted(&first, true);
    let mark = mic.mark();
    for sample in 1..=100 {
        mic.feed(stereo(sample)).unwrap();
    }
    let second = named_session("second");
    lock(&second.metadata).insert("capture_since".into(), json!(mark));
    attach(&transport, &second).await;
    mic.feed(stereo(101)).unwrap();
    for sample in 1_i16..=101 {
        assert_eq!(
            received(&mut received_frames).await,
            (
                "second".into(),
                Bytes::copy_from_slice(&(sample + 1).to_le_bytes())
            )
        );
    }
    transport.disconnect(&second).await.unwrap();
    transport.set_input_muted(&first, false);
    mic.feed(stereo(102)).unwrap();
    assert_eq!(
        received(&mut received_frames).await,
        ("first".into(), Bytes::from_static(&[103, 0]))
    );
    transport.close().await.unwrap();
    assert!(mic.started());
    assert_eq!(mic.start_count(), 1);
}
#[tokio::test]
async fn foreign_mark_rolls_back_the_attachment_and_a_malformed_mark_starts_live() {
    let mic = source();
    let backend = transport(Arc::clone(&mic));
    let active = named_session("existing");
    attach(&backend, &active).await;
    let retry = named_session("retry");
    lock(&retry.metadata).insert("capture_since".into(), json!(source().mark()));
    assert!(
        backend
            .accept_shared(Arc::clone(&retry), Arc::new(()))
            .await
            .is_err()
    );
    lock(&retry.metadata).insert("capture_since".into(), json!("wrong type"));
    attach(&backend, &retry).await;
    backend.close().await.unwrap();
    assert!(!mic.started());
}

#[tokio::test]
async fn replay_can_disconnect_its_own_session_without_holding_device_lifecycle() {
    let mic = source();
    let backend = Arc::new(transport(Arc::clone(&mic)));
    let mark = mic.mark();
    mic.feed(stereo(7)).unwrap();
    let weak = Arc::downgrade(&backend);
    let remove = backend
        .on_audio_received(Arc::new(move |session, _| {
            let backend = weak.upgrade().unwrap();
            Box::pin(async move { backend.disconnect(&session).await })
        }))
        .unwrap();
    let session = session();
    lock(&session.metadata).insert("capture_since".into(), json!(mark));
    let result = timeout(
        Duration::from_secs(2),
        backend.accept_shared(session, Arc::new(())),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    assert!(backend.media().is_none());
    remove();
}
#[tokio::test]
async fn marked_pcm_reaches_the_realtime_provider_then_capture_continues_live() {
    let mic = source();
    let provider = Arc::new(MockRealtimeProvider::default());
    let backend = Arc::new(transport(Arc::clone(&mic)));
    let channel = RealtimeVoiceChannel::new(
        ChannelId::new("voice").unwrap(),
        Arc::<MockRealtimeProvider>::clone(&provider),
        Arc::<LocalAudioBackend>::clone(&backend),
        RealtimeVoiceChannelOptions {
            input_sample_rate: 16000,
            ..RealtimeVoiceChannelOptions::default()
        },
    )
    .unwrap();
    mic.start().unwrap();
    mic.feed(stereo(0)).unwrap();
    let mark = mic.mark();
    mic.feed(stereo(8)).unwrap();
    let start = StartSessionOptions {
        metadata: [("capture_since".into(), json!(mark))]
            .into_iter()
            .collect(),
        ..StartSessionOptions::default()
    };
    let session = channel
        .start_session(
            RoomId::new("room").unwrap(),
            ParticipantId::new("user").unwrap(),
            Arc::new(()),
            start,
        )
        .await
        .unwrap();
    mic.feed(stereo(10)).unwrap();
    timeout(Duration::from_secs(2), async {
        while provider.sent_audio().len() < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        provider.sent_audio(),
        [
            (session.id.clone(), Bytes::from_static(&[9, 0])),
            (session.id.clone(), Bytes::from_static(&[11, 0]))
        ]
    );
    channel.end_session(&session).await;
    channel.close().await;
    assert!(mic.started());
}
