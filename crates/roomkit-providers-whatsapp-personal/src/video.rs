//! One bounded pair of encoded video ports per direct video call.
//! The SDK owns packetization and media keys. No codec or Python runs on its worker.

use std::{
    convert::Infallible,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

use tokio::sync::Notify;
use whatsapp_rust::{
    async_channel::{self, Receiver, Sender},
    voip::{
        CallEvent, CallHandle, KeyframeUrgency, TimedVideoFrame, VideoFrame as SdkFrame,
        VideoSource,
    },
    wacore::voip::h264::{H264_MAX_AU_BYTES, au_has_idr, split_annexb},
};

use crate::{Error, Session};

/// One remote H.264 access unit, without signaling or participant identifiers.
pub struct VideoFrame {
    /// Complete encoded picture with Annex B start codes.
    pub data: Vec<u8>,
    /// True only for an IDR picture, not for parameter sets alone.
    pub keyframe: bool,
    /// Camera orientation in quarter turns.
    pub orientation: u8,
    /// Capture time in ticks of the wrapping 90 kHz RTP clock.
    pub timestamp: u32,
}

impl std::fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrame")
            .field("size", &self.data.len())
            .field("keyframe", &self.keyframe)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
pub(super) struct Controls {
    request_peer: Notify,
    needs_idr: AtomicBool,
    orientation: AtomicU8,
    rotated: Notify,
}

pub(super) struct Video {
    input: Sender<TimedVideoFrame>,
    output: Receiver<SdkFrame>,
    controls: Arc<Controls>,
    shed_input: AtomicBool,
    shed_output: AtomicBool,
}

pub(super) struct Source(Receiver<TimedVideoFrame>);

impl VideoSource for Source {
    fn timed_frames(&self) -> Option<Receiver<TimedVideoFrame>> {
        Some(self.0.clone())
    }

    fn frames(&self) -> Receiver<Vec<u8>> {
        // The SDK only reads the legacy fixed-rate port if timed_frames is None.
        async_channel::bounded(1).1
    }
}

pub(super) struct Ports {
    pub source: Source,
    pub sink: Sender<SdkFrame>,
    pub controls: Arc<Controls>,
}

pub(super) fn channels() -> (Video, Ports) {
    let (input, source) = async_channel::bounded(2);
    let (sink, output) = async_channel::bounded(4);
    let controls = Arc::new(Controls::default());
    (
        Video {
            input,
            output,
            controls: Arc::clone(&controls),
            shed_input: AtomicBool::new(false),
            shed_output: AtomicBool::new(false),
        },
        Ports {
            source: Source(source),
            sink,
            controls,
        },
    )
}

// Polled alongside hangup so a stalled orientation announcement can never delay it.
pub(super) async fn drive(handle: &CallHandle, controls: Option<&Controls>) -> Infallible {
    let Some(controls) = controls else {
        return std::future::pending().await;
    };
    let mut events = handle.take_events();
    loop {
        tokio::select! {
            () = controls.request_peer.notified() => {
                handle.request_peer_keyframe(KeyframeUrgency::Coalesced);
            }
            () = controls.rotated.notified() => {
                let orientation = controls.orientation.load(Ordering::Relaxed);
                // Signaling counts quarter turns opposite to RTP frame rotation.
                drop(handle.set_video_orientation(orientation.wrapping_neg() & 3).await);
            }
            event = async {
                match &mut events {
                    Some(events) => events.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Ok(CallEvent::VideoKeyframeNeeded) = event {
                    controls.needs_idr.store(true, Ordering::Relaxed);
                } else if event.is_err() {
                    events = None;
                }
            }
        }
    }
}

impl Video {
    fn write(&self, data: &[u8], timestamp: u32, orientation: u8) -> Result<bool, Error> {
        if orientation > 3 {
            return Err(Error::Invalid("Expected camera orientation in 0..=3"));
        }
        if data.len() > H264_MAX_AU_BYTES
            || !(data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]))
            || split_annexb(data).next().is_none()
        {
            return Err(Error::Invalid(
                "Expected an H.264 Annex B access unit up to 4 MiB",
            ));
        }
        // Dropping one predicted picture breaks the chain until an IDR.
        if self.shed_input.load(Ordering::Relaxed) && !au_has_idr(data) {
            return Ok(false);
        }
        let frame = TimedVideoFrame::builder()
            .data(data.to_vec())
            .timestamp(timestamp)
            // RTP frame metadata takes priority over device_orientation on the peer.
            .orientation(orientation)
            .build();
        if self.input.try_send(frame).is_err() {
            self.shed_input.store(true, Ordering::Relaxed);
            self.controls.needs_idr.store(true, Ordering::Relaxed);
            return Ok(false);
        }
        self.shed_input.store(false, Ordering::Relaxed);
        if self
            .controls
            .orientation
            .swap(orientation, Ordering::Relaxed)
            != orientation
        {
            self.controls.rotated.notify_one();
        }
        Ok(true)
    }

    fn read(&self) -> Option<VideoFrame> {
        // The SDK drops at a full sink. Discard the backlog and recover at a
        // fresh IDR instead of displaying a delayed or corrupt picture.
        if self.output.is_full() {
            for _ in 0..self.output.len() {
                drop(self.output.try_recv());
            }
            self.shed_output.store(true, Ordering::Relaxed);
            self.controls.request_peer.notify_one();
            return None;
        }
        let frame = self.output.try_recv().ok()?;
        if frame.sender.is_some() || frame.pid.is_some() || frame.device.is_some() {
            return None;
        }
        let keyframe = au_has_idr(&frame.data);
        if self.shed_output.load(Ordering::Relaxed) && !keyframe {
            return None;
        }
        self.shed_output.store(false, Ordering::Relaxed);
        Some(VideoFrame {
            data: frame.data,
            keyframe,
            orientation: frame.orientation & 3,
            timestamp: frame.timestamp,
        })
    }
}

impl Session {
    fn active_video(&self) -> Option<&Video> {
        self.video
            .get()
            .filter(|_| !self.stop.is_cancelled() && self.state() == "answered")
    }

    /// Queue a complete Annex B picture. Returns false on backpressure or after hangup.
    /// Timestamp is in 90 kHz ticks, orientation in quarter turns.
    ///
    /// # Errors
    /// Returns an error for invalid framing, size or orientation.
    pub fn write_video(&self, data: &[u8], timestamp: u32, orientation: u8) -> Result<bool, Error> {
        let Some(video) = self.active_video() else {
            return Ok(false);
        };
        video.write(data, timestamp, orientation)
    }

    /// Take one remote H.264 access unit without waiting.
    pub fn read_video(&self) -> Option<VideoFrame> {
        self.active_video()?.read()
    }

    /// Request an IDR picture from the peer. Repeated requests are coalesced.
    pub fn request_video_keyframe(&self) {
        if let Some(video) = self.active_video() {
            video.controls.request_peer.notify_one();
        }
    }

    /// Consume a request for the local encoder to produce a new IDR picture.
    pub fn take_video_keyframe_request(&self) -> bool {
        self.active_video()
            .is_some_and(|video| video.controls.needs_idr.swap(false, Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;
    use tokio_util::sync::CancellationToken;

    const IDR: &[u8] = &[0, 0, 0, 1, 0x65, 1];
    const DELTA: &[u8] = &[0, 0, 1, 0x41, 2];

    #[test]
    fn timed_source_and_direct_sink_preserve_encoded_pictures_only_during_call() {
        let (line, worker) = Session::channels(true, CancellationToken::new());
        let (video, ports) = channels();
        line.video.get_or_init(|| video);
        let source = ports.source.timed_frames().unwrap();
        assert!(!line.write_video(IDR, 1, 0).unwrap());
        worker.status.send_replace(Status::Answered);
        assert!(line.write_video(IDR, u32::MAX, 3).unwrap());
        let sent = source.try_recv().unwrap();
        assert_eq!(sent.data, IDR);
        assert_eq!(sent.timestamp, u32::MAX);
        assert_eq!(sent.orientation, 3);
        assert_eq!(ports.controls.orientation.load(Ordering::Relaxed), 3);
        let mut remote = SdkFrame::new(IDR.to_vec());
        remote.timestamp = 9000;
        remote.orientation = 1;
        ports.sink.try_send(remote.clone()).unwrap();
        let got = line.read_video().unwrap();
        assert_eq!(got.data, IDR);
        assert_eq!(got.timestamp, 9000);
        assert!(got.keyframe);
        assert_eq!(got.orientation, 1);
        remote.pid = Some(2);
        ports.sink.try_send(remote).unwrap();
        assert!(line.read_video().is_none());
        ports.sink.try_send(SdkFrame::new(DELTA.to_vec())).unwrap();
        line.close();
        assert!(line.read_video().is_none());
        assert!(!line.write_video(IDR, 1, 0).unwrap());
    }

    #[test]
    fn echo_preserves_rotation_across_portrait_and_landscape() {
        let (video, ports) = channels();
        let source = ports.source.timed_frames().unwrap();
        for (index, orientation) in [3, 0, 1, 2, 0].into_iter().enumerate() {
            let data = if index == 0 { IDR } else { DELTA };
            let mut remote = SdkFrame::new(data.to_vec());
            remote.orientation = orientation;
            remote.timestamp = u32::try_from(index).unwrap() * 6000;
            ports.sink.try_send(remote).unwrap();
            let frame = video.read().unwrap();
            assert!(
                video
                    .write(&frame.data, frame.timestamp, frame.orientation)
                    .unwrap()
            );
            let sent = source.try_recv().unwrap();
            assert_eq!(sent.orientation, orientation);
            assert_eq!(sent.data, frame.data);
            assert_eq!(sent.timestamp, frame.timestamp);
        }
    }

    #[test]
    fn reject_invalid_input_and_recover_at_idr_after_overload() {
        let (video, ports) = channels();
        let source = ports.source.timed_frames().unwrap();
        for invalid in [
            &[][..],
            &[0, 0, 1],
            &[0x65, 4],
            &vec![0; H264_MAX_AU_BYTES + 1],
        ] {
            assert!(video.write(invalid, 0, 0).is_err());
        }
        assert!(video.write(IDR, 0, 4).is_err());
        assert!(video.write(IDR, 0, 0).unwrap());
        assert!(video.write(DELTA, 1, 0).unwrap());
        assert!(!video.write(DELTA, 2, 0).unwrap());
        assert!(ports.controls.needs_idr.load(Ordering::Relaxed));
        source.try_recv().unwrap();
        assert!(!video.write(DELTA, 3, 0).unwrap());
        assert!(video.write(IDR, 4, 0).unwrap());
        while !ports.sink.is_full() {
            ports.sink.try_send(SdkFrame::new(DELTA.to_vec())).unwrap();
        }
        assert!(video.read().is_none());
        assert!(ports.sink.is_empty());
        for data in [DELTA, &[0, 0, 1, 0x67, 1]] {
            ports.sink.try_send(SdkFrame::new(data.to_vec())).unwrap();
            assert!(video.read().is_none());
        }
        ports.sink.try_send(SdkFrame::new(IDR.to_vec())).unwrap();
        assert!(video.read().unwrap().keyframe);
    }
}
