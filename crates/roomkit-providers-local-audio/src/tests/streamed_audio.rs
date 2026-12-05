//! The streaming transport owns resampling, backpressure and device drain.
use super::*;
use futures_util::{FutureExt, StreamExt, stream};
use roomkit::voice::AudioChunk;

#[tokio::test]
async fn a_full_playback_observer_queue_keeps_rendering_audio() {
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    let (captured, mut input) = mpsc::unbounded_channel();
    let _capture = backend.on_audio_received(Arc::new(move |_, bytes| {
        captured.send(bytes).unwrap();
        Box::pin(async { Ok(()) })
    }));
    let _remove = backend.on_audio_played(Arc::new(|_, _| {}));
    // Hold the single-threaded observer task off the device until its queue is full.
    for _ in 0..128 {
        media.render(&mut [0; 8], None);
    }
    backend
        .send_audio(
            &session,
            VoiceAudio::Bytes(Bytes::from_static(&[1, 0, 2, 0])),
        )
        .await
        .unwrap();
    backend.end_of_response(&session);
    let mut samples = [0; 8];
    media.render(&mut samples, None);
    assert_eq!(samples, [1, 2, 0, 0, 0, 0, 0, 0]);
    assert_eq!(backend.rendered_samples(&session), 2);
    media.render(&mut samples, None);
    let voice = Bytes::from_static(&[9, 0]);
    media.capture(voice.clone(), None);
    assert_eq!(received(&mut input).await, voice);
    backend.close().await.unwrap();
}

#[tokio::test]
async fn a_split_sample_is_rendered_before_the_stream_completes() {
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    let chunks = [vec![1], vec![0, 2, 0, 3, 0]].map(|data| {
        let mut chunk = AudioChunk::new(data.into());
        chunk.sample_rate = media.output_rate;
        Ok(chunk)
    });
    let speech = backend.send_audio(&session, VoiceAudio::Stream(stream::iter(chunks).boxed()));
    tokio::pin!(speech);
    assert!((&mut speech).now_or_never().is_none());
    let mut samples = [0; 8];
    media.render(&mut samples, None);
    assert_eq!(&samples[..3], &[1, 2, 3]);
    timeout(Duration::from_secs(1), speech)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(backend.rendered_samples(&session), 3);
    backend.close().await.unwrap();
}

#[tokio::test]
async fn interrupting_a_waiting_stream_releases_the_next_owner() {
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    let pending = backend.send_audio(&session, VoiceAudio::Stream(stream::pending().boxed()));
    tokio::pin!(pending);
    assert!((&mut pending).now_or_never().is_none());
    backend.interrupt(&session);
    let mut chunk = AudioChunk::new(vec![7, 0].into());
    chunk.sample_rate = media.output_rate;
    let next = backend.send_audio(
        &session,
        VoiceAudio::Stream(stream::iter([Ok(chunk)]).boxed()),
    );
    tokio::pin!(next);
    assert!((&mut next).now_or_never().is_none());
    pending.await.unwrap();
    let mut samples = [0; 8];
    media.render(&mut samples, None);
    assert_eq!(samples[0], 7);
    timeout(Duration::from_secs(1), next)
        .await
        .unwrap()
        .unwrap();
    backend.close().await.unwrap();
}

#[tokio::test]
async fn an_incomplete_sample_fails_and_discards_unplayed_audio() {
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    let chunk = AudioChunk::new(vec![1, 0, 2].into());
    let result = backend
        .send_audio(
            &session,
            VoiceAudio::Stream(stream::iter([Ok(chunk)]).boxed()),
        )
        .await;
    assert!(result.unwrap_err().to_string().contains("incomplete PCM16"));
    let mut samples = [0; 8];
    media.render(&mut samples, None);
    assert_eq!(samples, [0; 8]);
    backend.close().await.unwrap();
}

#[tokio::test]
async fn raw_pcm_and_synthesis_cannot_flush_each_others_queued_audio() {
    let backend = backend();
    let session = session();
    let media = attach(&backend, &session).await;
    backend
        .send_audio(&session, VoiceAudio::Bytes(Bytes::from_static(&[9, 0])))
        .await
        .unwrap();
    backend.end_of_response(&session);
    assert!(
        backend
            .send_audio(&session, VoiceAudio::Stream(stream::empty().boxed()))
            .await
            .is_err()
    );
    let mut out = [0; 8];
    media.render(&mut out, None);
    assert_eq!(out[0], 9);
    let pending = backend.send_audio(&session, VoiceAudio::Stream(stream::pending().boxed()));
    tokio::pin!(pending);
    assert!((&mut pending).now_or_never().is_none());
    assert!(
        backend
            .send_audio(&session, VoiceAudio::Bytes(Bytes::from_static(&[7, 0])))
            .await
            .is_err()
    );
    backend.interrupt(&session);
    pending.await.unwrap();
    backend.close().await.unwrap();
}
