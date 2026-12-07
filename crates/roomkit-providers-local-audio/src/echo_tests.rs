use super::tests::{attach, mock_devices, named_session, received};
use super::*;
use bytes::Bytes;
use roomkit::voice::{AecProvider, AudioFrame};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Default, Debug)]
struct Observed {
    // Each session must receive the same physical reference, including rendered silence.
    reference: Mutex<Vec<(String, u32, Bytes)>>,
    delays: Mutex<Vec<Option<u64>>>,
    reset: Mutex<Vec<String>>,
    active: std::sync::atomic::AtomicBool,
}
impl AecProvider for Observed {
    fn name(&self) -> &'static str {
        "test"
    }
    fn feed_reference(&self, frame: &AudioFrame, stream: &str) {
        lock(&self.reference).push((stream.into(), frame.sample_rate, frame.data.clone()));
    }
    fn process(&self, mut frame: AudioFrame, stream: &str) -> AudioFrame {
        lock(&self.delays).push(
            frame
                .metadata
                .get("stream_delay_ms")
                .and_then(serde_json::Value::as_u64),
        );
        frame.data = Bytes::copy_from_slice(stream.as_bytes());
        frame
    }
    fn set_active(&self, active: bool) {
        self.active
            .store(active, std::sync::atomic::Ordering::SeqCst);
    }
    fn reset(&self, key: &str) {
        lock(&self.reset).push(key.into());
    }
}

#[tokio::test]
async fn device_reference_and_processed_capture_follow_each_attached_session() {
    let engine = Arc::new(Observed::default());
    let mut backend = LocalAudioBackend::new(LocalAudioOptions {
        aec: Some(Arc::<Observed>::clone(&engine)),
        input_sample_rate: 24_000,
        output_sample_rate: 48_000,
        mute_mic_during_playback: false,
        ..LocalAudioOptions::default()
    })
    .unwrap();
    backend.open = mock_devices;
    assert!(backend.feeds_aec_reference());
    let first = named_session("A");
    let second = named_session("B");
    let media = attach(&backend, &first).await;
    attach(&backend, &second).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _unsubscribe = backend.on_audio_received(Arc::new(move |s, b| {
        let value = (s.id.clone(), b);
        let tx = tx.clone();
        Box::pin(async move {
            tx.send(value)?;
            Ok(())
        })
    }));
    let mut speaker = [99; 480];
    media.render(&mut speaker, Some(Duration::from_millis(11)));
    assert_eq!(speaker, [0; 480]);
    media.capture(Bytes::from_static(&[55, 0]), Some(Duration::from_millis(3)));
    for id in ["A", "B"] {
        assert_eq!(
            received(&mut rx).await,
            (id.to_owned(), Bytes::copy_from_slice(id.as_bytes()))
        );
    }
    {
        let reference = lock(&engine.reference);
        assert_eq!(reference.len(), 2);
        for ((stream, rate, pcm), id) in reference.iter().zip(["A", "B"]) {
            assert_eq!(stream, id);
            assert_eq!(*rate, 24_000);
            assert!(!pcm.is_empty() && pcm.iter().all(|&b| b == 0));
        }
    }
    backend.disconnect(&first).await.unwrap();
    assert!(engine.active.load(std::sync::atomic::Ordering::SeqCst));
    media.capture(Bytes::from_static(&[8, 0]), None);
    assert_eq!(received(&mut rx).await.0, "B");
    assert_eq!(*lock(&engine.delays), vec![Some(14), Some(14), None]);
    backend.close().await.unwrap();
    assert_eq!(*lock(&engine.reset), vec!["A", "B"]);
}

#[tokio::test]
async fn a_slow_capture_observer_cannot_disconnect_the_speaker() {
    let engine = Arc::new(Observed::default());
    let mut backend = LocalAudioBackend::new(LocalAudioOptions {
        aec: Some(Arc::<Observed>::clone(&engine)),
        ..Default::default()
    })
    .unwrap();
    backend.open = mock_devices;
    let session = named_session("listener");
    let media = attach(&backend, &session).await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let wait = Arc::clone(&entered);
    let _remove = backend.on_audio_received(Arc::new(move |_, _| {
        wait.notify_one();
        Box::pin(std::future::pending())
    }));
    media.capture(Bytes::from_static(&[0, 0]), None);
    tokio::time::timeout(Duration::from_secs(1), entered.notified())
        .await
        .unwrap();
    for i in 0..96 {
        media.render(&mut [0; 32], None);
        tokio::time::timeout(Duration::from_secs(1), async {
            while lock(&engine.reference).len() < i + 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    backend.close().await.unwrap();
}

#[tokio::test]
async fn the_echo_reference_contains_the_postprocessed_speaker_samples() {
    use roomkit::{
        Channel, VoiceChannel, VoiceChannelOptions,
        model::AudioContent,
        voice::{
            AudioChunk, AudioPostProcessor, TtsContext, TtsProvider, pipeline::AudioPipelineConfig,
        },
    };
    struct Tone;
    impl TtsProvider for Tone {
        fn synthesize<'a>(
            &'a self,
            _: &'a str,
            _: Option<&'a str>,
        ) -> VoiceFuture<'a, AudioContent> {
            unreachable!()
        }
        fn synthesize_stream<'a>(
            &'a self,
            _: &'a str,
            _: Option<&'a str>,
            _: Option<&'a TtsContext>,
        ) -> futures_util::stream::BoxStream<'a, Result<AudioChunk, ChannelError>> {
            Box::pin(futures_util::stream::once(async {
                Ok(AudioChunk::new(2000_i16.to_le_bytes().repeat(160).into()))
            }))
        }
    }

    #[derive(Debug)]
    struct Attenuate;
    impl AudioPostProcessor for Attenuate {
        fn name(&self) -> &'static str {
            "attenuate"
        }
        fn process(&self, frame: &AudioFrame, _: &str) -> Result<AudioFrame, ChannelError> {
            assert_eq!(frame.data.as_ref(), 2000_i16.to_le_bytes().repeat(160));
            Ok(AudioFrame {
                data: 1002_i16.to_le_bytes().repeat(160).into(),
                ..frame.clone()
            })
        }
    }

    let engine = Arc::new(Observed::default());
    let mut backend = LocalAudioBackend::new(LocalAudioOptions {
        aec: Some(Arc::<Observed>::clone(&engine)),
        rt_prebuffer_ms: 0,
        input_sample_rate: 16000,
        output_sample_rate: 16000,
        ..Default::default()
    })
    .unwrap();
    backend.open = mock_devices;
    let backend = Arc::new(backend);
    let session = named_session("listener");
    let media = attach(&backend, &session).await;
    let voice: VoiceChannel = VoiceChannel::new(
        session.channel_id.clone(),
        VoiceChannelOptions {
            backend: Some(Arc::<LocalAudioBackend>::clone(&backend)),
            tts: Some(Arc::new(Tone)),
            pipeline: Some(AudioPipelineConfig {
                postprocessors: vec![Arc::new(Attenuate)],
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let verify = async {
        while media.with_speaker(&session, |s| s.buffered()) < 160 {
            tokio::task::yield_now().await;
        }
        let mut samples = [0; 160];
        media.render(&mut samples, None);
        assert_eq!(samples, [1002; 160]);
        let pcm: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        loop {
            if lock(&engine.reference).iter().any(|(key, rate, data)| {
                key == "listener" && *rate == 16000 && data.as_ref() == pcm
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        let (spoken, ()) = tokio::join!(voice.say(&session, "tone", None), verify);
        spoken.unwrap();
    })
    .await
    .unwrap();
    voice.close().await;
}
