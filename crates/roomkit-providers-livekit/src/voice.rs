//! One lazily published microphone per bot, with interruptible playout.
use super::session::Session;
use livekit::{
    prelude::{LocalAudioTrack, LocalTrack, TrackPublishOptions, TrackSource},
    webrtc::{
        audio_frame::AudioFrame,
        audio_source::{RtcAudioSource, native::NativeAudioSource},
    },
};
use roomkit::{ChannelError, voice::AudioChunk};
use std::sync::{Arc, OnceLock};
use tokio::sync::{Mutex, watch};

type Publication = watch::Receiver<Option<Arc<NativeAudioSource>>>;

pub(super) struct Voice {
    queue_ms: u32,
    source: OnceLock<Publication>,
    write: Arc<Mutex<()>>,
    cut: watch::Sender<bool>,
}

impl Voice {
    pub(super) fn new(queue_ms: u32) -> Self {
        Self {
            queue_ms: queue_ms.div_ceil(10) * 10,
            source: OnceLock::new(),
            write: Arc::default(),
            cut: watch::Sender::new(false),
        }
    }

    pub(super) fn stop(&self) {
        self.signal(false);
    }

    pub(super) fn disconnect(&self) {
        self.signal(true);
    }

    fn signal(&self, disconnected: bool) {
        self.cut.send_modify(|ended| *ended |= disconnected);
        if let Some(slot) = self.source.get()
            && let Some(source) = slot.borrow().as_ref()
        {
            source.clear_buffer();
        }
    }

    pub(super) async fn publish(
        &self,
        session: &Arc<Session>,
        chunk: AudioChunk,
    ) -> Result<(), ChannelError> {
        let mut cut = self.cut.subscribe();
        if *session.stop.borrow() {
            return Err("LiveKit bot has left the room".into());
        }
        let frame = frame(&chunk)?;
        if frame.data.is_empty() {
            return Ok(());
        }
        let write = tokio::select! {biased;
            _=cut.changed()=>return cancelled(*session.stop.borrow()),
            write=Arc::clone(&self.write).lock_owned()=>write,
        };
        let mut ready = self
            .source
            .get_or_init(|| self.start(session, frame.sample_rate, frame.num_channels))
            .clone();
        let source = tokio::select! {biased;
            _=cut.changed()=>return cancelled(*session.stop.borrow()),
            result=ready.wait_for(Option::is_some)=>result
                .map_err(|_|"LiveKit voice publication failed")?.clone().ok_or("LiveKit voice unavailable")?,
        };
        if source.sample_rate() != frame.sample_rate || source.num_channels() != frame.num_channels
        {
            return Err("LiveKit voice format changed during a session".into());
        }
        capture(write, source, frame, self.queue_ms, cut).await
    }

    // A cancelled TTS write must not start a second publication.
    fn start(&self, session: &Arc<Session>, rate: u32, channels: u32) -> Publication {
        let (tx, rx) = watch::channel(None);
        let source = Arc::new(NativeAudioSource::new(
            livekit::webrtc::audio_source::AudioSourceOptions::default(),
            rate,
            channels,
            self.queue_ms,
        ));
        let owner = Arc::clone(session);
        tokio::spawn(async move {
            let track = LocalAudioTrack::create_audio_track(
                &format!("{}-voice", owner.bot.identity),
                RtcAudioSource::Native(source.as_ref().clone()),
            );
            let options = TrackPublishOptions {
                source: TrackSource::Microphone,
                ..Default::default()
            };
            if owner
                .rtc
                .local_participant()
                .publish_track(LocalTrack::Audio(track), options)
                .await
                .is_err()
            {
                drop(owner.finish(Some("voice publication failed".into())));
            } else {
                tx.send_replace(Some(source));
            }
        });
        rx
    }
}

fn cancelled(disconnected: bool) -> Result<(), ChannelError> {
    if disconnected {
        Err("LiveKit voice publication ended".into())
    } else {
        Ok(())
    }
}

// The native source accepts only one pending completion callback. Clearing
// its samples does not release that callback until the next audio tick.
// Keep the write permit until then, even if the caller drops its future.
async fn capture(
    write: tokio::sync::OwnedMutexGuard<()>,
    source: Arc<NativeAudioSource>,
    frame: AudioFrame<'static>,
    queue_ms: u32,
    cut: watch::Receiver<bool>,
) -> Result<(), ChannelError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _write = write;
        let width = frame.num_channels as usize;
        let window = (frame.sample_rate / 100 * queue_ms.div_ceil(10)) as usize * width;
        for samples in frame.data.chunks(window) {
            if tx.is_closed() || cut.has_changed().unwrap_or(true) {
                break;
            }
            let part = AudioFrame {
                sample_rate: frame.sample_rate,
                num_channels: frame.num_channels,
                samples_per_channel: u32::try_from(samples.len() / width)
                    .unwrap_or(frame.samples_per_channel),
                data: samples.into(),
            };
            if source.capture_frame(&part).await.is_err() {
                let _ = tx.send(Err("LiveKit voice capture failed"));
                return;
            }
        }
        if cut.has_changed().unwrap_or(true) {
            source.clear_buffer();
        }
        let _ = tx.send(Ok(*cut.borrow()));
    });
    let disconnected = rx.await.map_err(|_| "LiveKit voice task ended")??;
    cancelled(disconnected)
}

fn frame(chunk: &AudioChunk) -> Result<AudioFrame<'static>, ChannelError> {
    if chunk.format != "pcm_s16le"
        || !matches!(chunk.channels, 1 | 2)
        || !super::config::supported_rate(chunk.sample_rate)
        || !chunk
            .data
            .len()
            .is_multiple_of(usize::from(chunk.channels) * 2)
    {
        return Err(
            "LiveKit needs complete mono or stereo PCM16 samples at a supported rate".into(),
        );
    }
    let pcm: Vec<_> = chunk
        .data
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
        .collect();
    Ok(AudioFrame {
        sample_rate: chunk.sample_rate,
        num_channels: chunk.channels.into(),
        samples_per_channel: u32::try_from(pcm.len() / usize::from(chunk.channels))?,
        data: pcm.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_publication_failure_is_reported_even_when_cut() -> Result<(), ChannelError> {
        assert!(cancelled(true).is_err());
        cancelled(false)
    }

    #[tokio::test]
    async fn disconnect_before_the_first_native_write_fails_the_publication()
    -> Result<(), ChannelError> {
        let voice = Voice::new(10);
        let source = Arc::new(NativeAudioSource::new(
            livekit::webrtc::audio_source::AudioSourceOptions::default(),
            16_000,
            1,
            10,
        ));
        let mut chunk = AudioChunk::new(vec![1; 320].into());
        chunk.sample_rate = 16_000;
        let write = Arc::clone(&voice.write).lock_owned().await;
        let pending = capture(write, source, frame(&chunk)?, 10, voice.cut.subscribe());
        tokio::pin!(pending);
        assert!(futures_util::poll!(&mut pending).is_pending());
        voice.disconnect();
        // A concurrent playback stop cannot turn disconnection into success.
        voice.stop();
        assert!(pending.await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_capture_releases_the_native_callback_before_reuse()
    -> Result<(), ChannelError> {
        let voice = Voice::new(10);
        let source = Arc::new(NativeAudioSource::new(
            livekit::webrtc::audio_source::AudioSourceOptions::default(),
            16_000,
            1,
            10,
        ));
        let (_owner, slot) = watch::channel(Some(Arc::clone(&source)));
        assert!(voice.source.set(slot).is_ok());
        {
            let mut chunk = AudioChunk::new(vec![1; 32_000].into());
            chunk.sample_rate = 16_000;
            let first = capture(
                Arc::clone(&voice.write).lock_owned().await,
                Arc::clone(&source),
                frame(&chunk)?,
                10,
                voice.cut.subscribe(),
            );
            tokio::pin!(first);
            assert!(futures_util::poll!(&mut first).is_pending());
            tokio::task::yield_now().await;
            voice.stop();
        }
        let mut next = AudioChunk::new(vec![1; 320].into());
        next.sample_rate = 16_000;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            capture(
                Arc::clone(&voice.write).lock_owned().await,
                source,
                frame(&next)?,
                10,
                voice.cut.subscribe(),
            )
            .await
        })
        .await?
    }

    #[test]
    fn stereo_samples_and_empty_boundary_are_frame_aligned() -> Result<(), ChannelError> {
        let mut chunk = AudioChunk::new(vec![0, 128, 255, 127].into());
        chunk.channels = 2;
        let pcm = frame(&chunk)?;
        assert_eq!(pcm.samples_per_channel, 1);
        assert_eq!(pcm.data.as_ref(), [i16::MIN, i16::MAX]);
        chunk.data = vec![0, 1].into();
        assert!(frame(&chunk).is_err());
        chunk.data.clear();
        chunk.is_final = true;
        assert_eq!(frame(&chunk)?.samples_per_channel, 0);
        chunk.format = "pcm_f32le".into();
        assert!(frame(&chunk).is_err());
        Ok(())
    }
}
