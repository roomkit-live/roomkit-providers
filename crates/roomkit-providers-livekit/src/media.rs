//! One reader per explicitly requested publication.
use super::{LiveKitConfig, callbacks::Callbacks};
use futures_util::StreamExt;
use livekit::{
    prelude::{RemoteTrack, RemoteTrackPublication},
    webrtc::{
        audio_stream::native::NativeAudioStream,
        video_frame::{I420Buffer, VideoBuffer, VideoFormatType},
        video_stream::native::NativeVideoStream,
    },
};
use roomkit::{
    ConferenceTrack,
    model::ParticipantId,
    video::{VideoFrame, VideoFrameOptions},
    voice::{AudioFrame, AudioFrameOptions},
};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use tokio::task::JoinHandle;

pub(super) struct Tracks {
    rate: i32,
    channels: u16,
    publications: HashMap<String, (ConferenceTrack, RemoteTrackPublication)>,
    wanted: HashSet<String>,
    readers: HashMap<String, JoinHandle<()>>,
}

impl Tracks {
    pub(super) fn new(config: &LiveKitConfig) -> Self {
        Self {
            rate: config.audio_sample_rate.cast_signed(),
            channels: config.audio_channels,
            publications: HashMap::new(),
            wanted: HashSet::new(),
            readers: HashMap::new(),
        }
    }

    pub(super) fn subscribe(&mut self, id: &str, enable: bool) {
        let changed = if enable {
            self.wanted.insert(id.into())
        } else {
            self.stop(id);
            self.wanted.remove(id)
        };
        if changed && let Some((_, publication)) = self.publications.get(id) {
            publication.set_subscribed(enable);
        }
    }

    pub(super) fn insert(
        &mut self,
        track: ConferenceTrack,
        publication: RemoteTrackPublication,
    ) -> bool {
        let Entry::Vacant(entry) = self.publications.entry(track.id.clone()) else {
            return false;
        };
        if self.wanted.contains(&track.id) {
            publication.set_subscribed(true);
        }
        entry.insert((track, publication));
        true
    }

    pub(super) fn set_muted(&mut self, id: &str, muted: bool) -> Option<ConferenceTrack> {
        let (t, _) = self.publications.get_mut(id)?;
        t.muted = muted;
        Some(t.clone())
    }

    pub(super) fn stop(&mut self, id: &str) {
        if let Some(reader) = self.readers.remove(id) {
            reader.abort();
        }
    }

    pub(super) fn remove(&mut self, id: &str) -> Option<ConferenceTrack> {
        self.stop(id);
        self.wanted.remove(id);
        self.publications.remove(id).map(|(t, _)| t)
    }

    pub(super) fn departed(&mut self, id: &ParticipantId) {
        let gone: Vec<_> = self
            .publications
            .values()
            .filter(|(t, _)| &t.participant_id == id)
            .map(|(t, _)| t.id.clone())
            .collect();
        for sid in gone {
            self.remove(&sid);
        }
    }

    pub(super) fn clear(&mut self) {
        for (_, handle) in self.readers.drain() {
            handle.abort();
        }
        self.wanted.clear();
        self.publications.clear();
    }

    pub(super) fn received(
        &mut self,
        publication: &RemoteTrackPublication,
        track: RemoteTrack,
        cb: std::sync::Arc<Callbacks>,
    ) {
        let sid = publication.sid().to_string();
        self.stop(&sid);
        let Some((record, _)) = self
            .publications
            .get(&sid)
            .filter(|_| self.wanted.contains(&sid))
        else {
            publication.set_subscribed(false);
            return;
        };
        let mut record = record.clone();
        let publication = publication.clone();
        let channels = self.channels;
        let handle = match track {
            RemoteTrack::Audio(audio) => {
                let mut timestamp = 0.0;
                let mut stream =
                    NativeAudioStream::new(audio.rtc_track(), self.rate, i32::from(channels));
                tokio::spawn(async move {
                    while let Some(frame) = stream.next().await {
                        record.muted = publication.is_muted();
                        let data: Vec<_> =
                            frame.data.iter().flat_map(|v| v.to_le_bytes()).collect();
                        let options = AudioFrameOptions {
                            sample_rate: frame.sample_rate,
                            timestamp_ms: Some(timestamp),
                            channels,
                            ..Default::default()
                        };
                        timestamp += f64::from(frame.samples_per_channel) * 1000.0
                            / f64::from(frame.sample_rate);
                        if let Ok(input) = AudioFrame::new(data.into(), options) {
                            cb.on_track_audio
                                .notify(|f| f(record.clone(), input.clone()))
                                .await;
                        }
                    }
                })
            }
            RemoteTrack::Video(video) => {
                let mut sequence = 0;
                let mut stream = NativeVideoStream::new(video.rtc_track());
                tokio::spawn(async move {
                    while let Some(frame) = stream.next().await {
                        record.muted = publication.is_muted();
                        let time = timestamp_ms(frame.timestamp_us);
                        if let Some(input) =
                            video_frame(&frame.buffer.as_ref().to_i420(), time, sequence)
                        {
                            cb.on_track_video
                                .notify(|f| f(record.clone(), input.clone()))
                                .await;
                            sequence += 1;
                        }
                    }
                })
            }
        };
        self.readers.insert(sid, handle);
    }
}

impl Drop for Tracks {
    fn drop(&mut self) {
        self.clear();
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "RTC timestamps retain microsecond precision for over 280 years"
)]
fn timestamp_ms(micros: i64) -> f64 {
    micros as f64 / 1000.0
}

fn video_frame(buffer: &I420Buffer, time: f64, sequence: u64) -> Option<VideoFrame> {
    let (width, height) = (buffer.width(), buffer.height());
    // libyuv's ABGR is stored as R, G, B, A. Convert with the source
    // strides, then strip alpha in place for RoomKit vision providers.
    let stride = width.checked_mul(4)?;
    let size = usize::try_from(stride.checked_mul(height)?).ok()?;
    let mut pixels = vec![0; size];
    let source: &dyn VideoBuffer = buffer;
    source.to_argb(
        VideoFormatType::ABGR,
        &mut pixels,
        stride,
        i32::try_from(width).ok()?,
        i32::try_from(height).ok()?,
    );
    for i in 0..size / 4 {
        pixels.copy_within(4 * i..4 * i + 3, 3 * i);
    }
    pixels.truncate(size / 4 * 3);
    VideoFrame::new(
        pixels.into(),
        VideoFrameOptions {
            width,
            height,
            codec: "raw_rgb24".into(),
            keyframe: true,
            timestamp_ms: Some(time),
            sequence,
            ..Default::default()
        },
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_preserves_signed_time_and_sequence() -> Result<(), &'static str> {
        let buffer = I420Buffer::new_black(4, 4);
        let frame = video_frame(&buffer, timestamp_ms(-123_450), 7).ok_or("bad frame")?;
        assert_eq!(frame.sequence, 7);
        assert_eq!(frame.timestamp_ms, Some(-123.45));
        assert_eq!(frame.codec, "raw_rgb24");
        assert_eq!(frame.data.len(), 48);
        Ok(())
    }

    #[test]
    fn video_converts_odd_sized_i420_to_red_rgb_pixels() -> Result<(), &'static str> {
        let mut buffer = I420Buffer::new(5, 3);
        let (y, u, v) = buffer.data_mut();
        y.fill(81);
        u.fill(90);
        v.fill(240);
        let frame = video_frame(&buffer, 0.0, 0).ok_or("bad frame")?;
        assert_eq!(frame.data.len(), 45);
        for pixel in frame.data.as_chunks::<3>().0 {
            assert!(matches!(pixel, [250..=255, 0..=4, 0..=4]), "{pixel:?}");
        }
        Ok(())
    }
}
