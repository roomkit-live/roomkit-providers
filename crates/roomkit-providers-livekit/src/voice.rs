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
    write: Mutex<()>,
    cut: watch::Sender<()>,
}

impl Voice {
    pub(super) fn new(queue_ms: u32) -> Self {
        Self {
            queue_ms: queue_ms.div_ceil(10) * 10,
            source: OnceLock::new(),
            write: Mutex::new(()),
            cut: watch::Sender::new(()),
        }
    }

    pub(super) fn stop(&self) {
        self.cut.send_replace(());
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
        let send = async {
            let _write = self.write.lock().await;
            let mut ready = self
                .source
                .get_or_init(|| self.start(session, frame.sample_rate, frame.num_channels))
                .clone();
            let source = ready
                .wait_for(Option::is_some)
                .await
                .map_err(|_| "LiveKit voice publication failed")?
                .clone()
                .ok_or("LiveKit voice unavailable")?;
            if source.sample_rate() != frame.sample_rate
                || source.num_channels() != frame.num_channels
            {
                return Err("LiveKit voice format changed during a session".into());
            }
            source
                .capture_frame(&frame)
                .await
                .map_err(|_| "LiveKit voice capture failed".into())
        };
        tokio::select! {biased;
            _=cut.changed()=>Ok(()),
            result=send=>result,
        }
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

fn frame(chunk: &AudioChunk) -> Result<AudioFrame<'static>, ChannelError> {
    if chunk.format != "pcm_s16le"
        || !matches!(chunk.channels, 1 | 2)
        || !matches!(
            chunk.sample_rate,
            8000 | 16000 | 24000 | 32000 | 44100 | 48000
        )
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
