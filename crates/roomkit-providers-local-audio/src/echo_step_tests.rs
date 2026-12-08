//! The canceller's reference and capture stay in step whatever a session hears (RFC §12.3.4).
use super::tests::{attach, mock_devices, named_session};
use super::*;
use bytes::Bytes;
use roomkit::voice::{AecProvider, AudioFrame, CaptureOptions, MockCaptureSource};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts the samples each side of a canceller was given.
#[derive(Default, Debug)]
struct Counted {
    reference: AtomicUsize,
    capture: AtomicUsize,
}
impl AecProvider for Counted {
    fn name(&self) -> &'static str {
        "counted"
    }
    fn feed_reference(&self, frame: &AudioFrame, _: &str) {
        self.reference
            .fetch_add(frame.data.len() / 2, Ordering::SeqCst);
    }
    fn process(&self, frame: AudioFrame, _: &str) -> AudioFrame {
        self.capture
            .fetch_add(frame.data.len() / 2, Ordering::SeqCst);
        frame
    }
}

/// One session at 16 kHz whose microphone is the transport's or a shared one.
struct Room {
    backend: LocalAudioBackend,
    session: Arc<VoiceSession>,
    media: Arc<Media>,
    shared: Option<Arc<MockCaptureSource>>,
    heard: Arc<Mutex<Vec<i16>>>,
}
impl Room {
    async fn open(aec: Arc<dyn AecProvider>, shared: bool, half_duplex: bool) -> Self {
        let options = LocalAudioOptions {
            aec: Some(aec),
            output_sample_rate: 16_000,
            rt_prebuffer_ms: 0,
            mute_mic_during_playback: half_duplex,
            ..LocalAudioOptions::default()
        };
        let shared = shared.then(|| {
            let source = MockCaptureSource::new(CaptureOptions::default()).unwrap();
            source.start().unwrap();
            Arc::new(source)
        });
        let mut backend = match &shared {
            Some(source) => LocalAudioBackend::with_capture_source(
                options,
                Arc::<MockCaptureSource>::clone(source),
            ),
            None => LocalAudioBackend::new(options),
        }
        .unwrap();
        backend.open = mock_devices;
        let heard = Arc::new(Mutex::new(Vec::new()));
        let received = Arc::clone(&heard);
        let _unsubscribe = backend.on_audio_received(Arc::new(move |_, pcm: Bytes| {
            lock(&received).extend(
                pcm.as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(i16::from_le_bytes),
            );
            Box::pin(async { Ok(()) })
        }));
        let session = named_session("call");
        let media = attach(&backend, &session).await;
        Self {
            backend,
            session,
            media,
            shared,
            heard,
        }
    }
    fn play(&self, pcm: &[i16]) -> Vec<i16> {
        self.media
            .append(&self.session, &media::pcm_bytes(pcm))
            .unwrap();
        let mut block = vec![0; pcm.len()];
        self.media.render(&mut block, None);
        block
    }
    fn capture(&self, pcm: &[i16]) {
        let pcm = media::pcm_bytes(pcm);
        match &self.shared {
            Some(source) => source.feed(pcm).unwrap(),
            None => self.media.capture(pcm, None),
        }
    }
}
async fn settle() {
    for _ in 0..300 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_microphone_the_session_does_not_hear_still_runs_through_the_canceller() {
    // Python: tests/test_voice_local.py::TestLocalAudioSpeakerPlayback::test_muted_capture_still_runs_through_the_aec
    for shared in [false, true] {
        for silenced in ["muted", "gated", "half-duplex"] {
            let aec = Arc::new(Counted::default());
            let room = Room::open(
                Arc::<Counted>::clone(&aec),
                shared,
                silenced == "half-duplex",
            )
            .await;
            room.backend
                .set_input_muted(&room.session, silenced == "muted");
            room.backend
                .set_input_gated(&room.session, silenced == "gated");
            room.play(&[5; 320]);
            room.capture(&[7; 320]);
            settle().await;
            assert_eq!(aec.capture.load(Ordering::SeqCst), 320, "{silenced}");
            assert!(lock(&room.heard).is_empty(), "{silenced}");
            room.backend.close().await.unwrap();
        }
    }
}

#[tokio::test]
async fn what_one_side_loses_is_silence_for_the_canceller() {
    // The handoff holds 64 blocks. Nothing reads it while the devices go on, so each
    // side loses another amount of audio.
    for shared in [false, true] {
        for (played, captured) in [(320, 160), (160, 320)] {
            let aec = Arc::new(Counted::default());
            let room = Room::open(Arc::<Counted>::clone(&aec), shared, false).await;
            for _ in 0..50 {
                for _ in 0..320 / played {
                    room.play(&vec![5; played]);
                }
                for _ in 0..320 / captured {
                    room.capture(&vec![7; captured]);
                }
            }
            settle().await;
            assert!(room.media.lost_input() > 0);
            room.play(&vec![5; played]);
            room.capture(&vec![7; captured]);
            settle().await;
            assert_eq!(
                aec.reference.load(Ordering::SeqCst) + captured,
                aec.capture.load(Ordering::SeqCst) + played,
            );
            room.backend.close().await.unwrap();
        }
    }
}

#[cfg(feature = "webrtc-aec")]
#[tokio::test]
async fn the_echo_stays_cancelled_after_a_mute_and_after_a_stall() {
    const ADAPTED: usize = 200;
    for shared in [false, true] {
        for muted in [true, false] {
            let room = Room::open(Arc::new(WebRtcAecProvider::new(None)), shared, false).await;
            // A 40 ms acoustic path.
            let mut air = std::collections::VecDeque::from(vec![0_i16; 640]);
            let mut rng = 7_u32;
            let (mut echo, mut left) = (0.0, 0.0);
            for tick in 0..ADAPTED + 150 {
                let far: Vec<_> = std::iter::repeat_with(|| {
                    rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let sample = (rng >> 16) as i16;
                    sample / 5
                })
                .take(320)
                .collect();
                air.extend(room.play(&far));
                for _ in 0..2 {
                    let mic: Vec<_> = air.drain(..160).map(|s| s / 3).collect();
                    room.capture(&mic);
                    if tick >= ADAPTED + 100 {
                        echo += energy(&mic);
                    }
                }
                let disturbed = (ADAPTED..ADAPTED + 75).contains(&tick);
                room.backend
                    .set_input_muted(&room.session, muted && disturbed);
                if muted || !disturbed {
                    settle().await;
                }
                let heard = std::mem::take(&mut *lock(&room.heard));
                if tick >= ADAPTED + 100 {
                    left += energy(&heard);
                }
            }
            let attenuation = 10.0 * (echo / left).log10();
            assert!(
                attenuation > 35.0,
                "shared {shared}, muted {muted}: {attenuation} dB"
            );
            room.backend.close().await.unwrap();
        }
    }
}
#[cfg(feature = "webrtc-aec")]
fn energy(pcm: &[i16]) -> f64 {
    pcm.iter().map(|s| f64::from(*s).powi(2)).sum()
}
