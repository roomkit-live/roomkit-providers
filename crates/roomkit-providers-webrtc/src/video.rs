//! Encoded pictures from the participant's video sections. Nothing is transcoded.
use super::{
    assembly::{Assembled, Assembler},
    codec::VideoCodec,
    connection::{State, signaled},
    display::{Display, Picture},
    lock,
};
use roomkit::{
    ChannelError,
    video::{VideoFrame, VideoFrameOptions, VideoSession},
};
use rtc::rtcp::{
    Packet,
    payload_feedbacks::{
        picture_loss_indication::PictureLossIndication,
        receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate,
    },
};
use std::{
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, mpsc, watch};
use uuid::Uuid;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};

const INCOMING: usize = 8;
/// Ask again while no picture can be decoded.
const RETRY: Duration = Duration::from_millis(500);
/// Browsers send keyframes on request only. A consumer can start at any time.
const REFRESH: Duration = Duration::from_secs(5);
/// Frame metadata that names the call and section of a picture. A relayed frame keeps it,
/// which lets the transport adapt its source to the viewer.
pub(super) const CALL: &str = "webrtc_call";
pub(super) const SOURCE: &str = "webrtc_source";

/// A video section of the call. Its place in the offer decides which one it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Camera,
    Screen,
}
impl Source {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Screen => "screen",
        }
    }
}

/// One negotiated video section, in both directions.
pub(super) struct Video {
    pub(super) source: Source,
    pub(super) codec: VideoCodec,
    /// Identifies the outbound track in keyframe requests.
    pub(super) ssrc: u32,
    pub(super) refresh: Notify,
    pub(super) live: watch::Sender<bool>,
    /// Present when the participant accepts video in this section.
    pub(super) display: Option<Display>,
    session: OnceLock<Arc<VideoSession>>,
    attached: watch::Sender<bool>,
    /// The call whose video this participant watches here.
    feed: Mutex<Option<(Weak<State>, Source)>>,
}

impl Video {
    pub(super) fn new(
        source: Source,
        codec: VideoCodec,
        receives: bool,
    ) -> (Self, Option<mpsc::Receiver<Picture>>) {
        let (display, pictures) = receives.then(Display::new).unzip();
        let video = Self {
            source,
            codec,
            ssrc: Uuid::new_v4().as_fields().0.max(1),
            refresh: Notify::new(),
            live: watch::channel(false).0,
            display,
            session: OnceLock::new(),
            attached: watch::channel(false).0,
            feed: Mutex::default(),
        };
        (video, pictures)
    }

    pub(super) fn session(&self) -> Option<&Arc<VideoSession>> {
        self.session.get()
    }

    pub(super) fn attach(&self, session: Arc<VideoSession>) {
        if self.session.set(session).is_ok() {
            self.attached.send_replace(true);
        }
    }

    /// Remember where relayed frames come from, to pass keyframe requests on.
    pub(super) fn follow(&self, call: &Arc<State>, source: Source) {
        let mut feed = lock(&self.feed);
        if !feed
            .as_ref()
            .is_some_and(|(from, kind)| *kind == source && from.as_ptr() == Arc::as_ptr(call))
        {
            *feed = Some((Arc::downgrade(call), source));
        }
    }

    /// The participant, or the queue towards it, needs a new keyframe.
    pub(super) fn keyframe_requested(&self) {
        let feed = lock(&self.feed).clone();
        if let Some((call, source)) = feed
            && let Some(call) = call.upgrade()
            && let Some(video) = call.video(source)
        {
            video.refresh.notify_one();
        }
    }
}

/// Report the video path once the call is attached and connected, then hold until hangup.
pub(super) async fn announce(state: &State, video: &Video) -> Result<(), ChannelError> {
    state.connected().await?;
    signaled(&video.attached).await;
    let binding = lock(&state.binding).clone();
    if let Some((_, transport)) = binding
        && let Some(inner) = transport.upgrade()
        && let Some(session) = video.session()
    {
        inner.video_ready(video.source, session);
        video.live.send_replace(true);
        video.refresh.notify_one();
    }
    std::future::pending().await
}

/// Turns reassembled pictures into frames, from a keyframe on and after each loss.
struct Pictures {
    codec: VideoCodec,
    waiting: bool,
    size: Option<(u32, u32)>,
    clock: Option<(u32, i64)>,
    sequence: u64,
}
impl Pictures {
    fn new(codec: VideoCodec) -> Self {
        Self {
            codec,
            waiting: true,
            size: None,
            clock: None,
            sequence: 0,
        }
    }
    fn frame(&mut self, picture: Assembled) -> Option<VideoFrame> {
        let ticks = self.clock.map_or(0, |(last, total)| {
            let step = picture.timestamp.wrapping_sub(last).cast_signed();
            total + i64::from(step)
        });
        self.clock = Some((picture.timestamp, ticks));
        self.waiting |= picture.after_loss;
        let content = self.codec.inspect(&picture.data);
        self.size = content.size.or(self.size);
        if self.waiting && !content.keyframe {
            return None;
        }
        let (width, height) = self.size?;
        let time = Duration::from_micros(u64::try_from(ticks).unwrap_or(0) * 100 / 9);
        let frame = VideoFrame::new(
            picture.data,
            VideoFrameOptions {
                codec: self.codec.as_str().into(),
                width,
                height,
                timestamp_ms: Some(time.as_secs_f64() * 1000.0),
                keyframe: content.keyframe,
                sequence: self.sequence,
                ..Default::default()
            },
        )
        .ok()?;
        self.waiting = false;
        self.sequence += 1;
        Some(frame)
    }
}

/// Run RoomKit's frame callbacks away from the network tasks. They can decode and filter.
fn deliver(state: Arc<State>, source: Source) -> mpsc::Sender<VideoFrame> {
    let (sender, mut frames) = mpsc::channel::<VideoFrame>(INCOMING);
    tokio::task::spawn_blocking(move || {
        while let Some(mut frame) = frames.blocking_recv() {
            let binding = lock(&state.binding).clone();
            if let Some((call, transport)) = binding
                && let Some(inner) = transport.upgrade()
                && let Some(session) = state.video(source).and_then(Video::session)
            {
                frame.metadata.insert(CALL.into(), call.id.clone().into());
                frame.metadata.insert(SOURCE.into(), source.name().into());
                inner.video_received(source, session, &frame);
            }
        }
    });
    sender
}

pub(super) async fn receive(
    state: &Arc<State>,
    video: &Video,
    track: Arc<dyn TrackRemote>,
) -> Result<(), ChannelError> {
    let media_ssrc = *track.ssrcs().await.first().ok_or("video without SSRC")?;
    let mut packets = Assembler::new(video.codec);
    let mut pictures = Pictures::new(video.codec);
    let frames = deliver(Arc::clone(state), video.source);
    let mut retry = tokio::time::interval(RETRY);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut requested = Instant::now();
    loop {
        let mut limit = None;
        let refresh = tokio::select! {
            () = video.refresh.notified() => true,
            () = state.network.congested.notified() => {
                limit = state.network.limit(Instant::now());
                false
            }
            _ = retry.tick() => {
                limit = state.network.limit(Instant::now());
                pictures.waiting || requested.elapsed() >= REFRESH
            }
            event = track.poll() => match event {
                Some(TrackRemoteEvent::OnRtpPacket(packet)) => {
                    let waited = pictures.waiting;
                    let now = Instant::now();
                    packets.push(now, packet);
                    while let Some(picture) = packets.pop(now) {
                        let Some(frame) = pictures.frame(picture) else {
                            continue;
                        };
                        // Before the call is live, nobody would see this picture.
                        if !*video.live.borrow() {
                            pictures.waiting = true;
                            continue;
                        }
                        match frames.try_send(frame) {
                            Ok(()) => (),
                            Err(mpsc::error::TrySendError::Full(_)) => pictures.waiting = true,
                            Err(mpsc::error::TrySendError::Closed(_)) => {
                                return Err("video consumer failed".into());
                            }
                        }
                    }
                    pictures.waiting && !waited
                }
                None | Some(TrackRemoteEvent::OnEnded | TrackRemoteEvent::OnError) => return Ok(()),
                Some(_) => false,
            },
        };
        let mut reports: Vec<Box<dyn Packet>> = Vec::new();
        if let Some(limit) = limit {
            #[expect(
                clippy::cast_precision_loss,
                reason = "the packet holds 18 bits of mantissa"
            )]
            reports.push(Box::new(ReceiverEstimatedMaximumBitrate {
                sender_ssrc: 0,
                bitrate: limit as f32,
                ssrcs: vec![media_ssrc],
            }));
        }
        if refresh && *video.live.borrow() {
            requested = Instant::now();
            reports.push(Box::new(PictureLossIndication {
                sender_ssrc: 0,
                media_ssrc,
            }));
        }
        if !reports.is_empty() {
            track.write_rtcp(reports).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(first: u8, timestamp: u32, after_loss: bool) -> Assembled {
        let data = if first & 1 == 0 {
            vec![first, 0, 0, 0x9d, 1, 0x2a, 64, 0, 48, 0]
        } else {
            vec![first; 10]
        };
        Assembled {
            data: data.into(),
            timestamp,
            after_loss,
        }
    }

    #[test]
    fn a_loss_holds_deltas_until_the_next_keyframe() {
        let mut pictures = Pictures::new(VideoCodec::Vp8);
        assert!(pictures.frame(picture(1, u32::MAX - 3899, false)).is_none());
        // The RTP clock wraps between these two pictures.
        let first = pictures.frame(picture(0, u32::MAX - 899, false)).unwrap();
        assert!(first.keyframe);
        assert_eq!((first.width, first.height, first.sequence), (64, 48, 0));
        let delta = pictures.frame(picture(1, 2100, false)).unwrap();
        assert!(!delta.keyframe);
        assert_eq!((delta.width, delta.height, delta.sequence), (64, 48, 1));
        let elapsed = delta.timestamp_ms.unwrap() - first.timestamp_ms.unwrap();
        assert!((elapsed - 33.333).abs() < 0.01, "{elapsed}");
        assert!(pictures.frame(picture(1, 5100, true)).is_none());
        assert!(pictures.waiting);
        assert!(pictures.frame(picture(1, 8100, false)).is_none());
        assert_eq!(
            pictures.frame(picture(0, 11_100, false)).unwrap().sequence,
            2
        );
        assert!(!pictures.waiting);
    }
}
