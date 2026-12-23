//! Video of a call, from RTP to the room and back.
use super::*;
use crate::video::{SOURCE, Source};
use futures_util::stream;
use roomkit::{
    AttachChannelOptions, AudioVideoChannel, AudioVideoChannelOptions, Channel, CreateRoomOptions,
    RoomKit, RoomKitOptions, framework_aware,
    video::{
        AudioVideoBackend, VideoBackend, VideoBridgeConfig, VideoChannel, VideoChannelOptions,
        VideoChunk, VideoFrame, VideoJoinOptions, VideoOutput, VideoSession,
    },
    voice::JoinOptions,
};
use rtc::{
    interceptor::{Interceptor, Packet, Registry, Slot, StreamInfo, TaggedPacket},
    media::io::sample_builder::SampleBuilder,
    rtcp::payload_feedbacks::{
        picture_loss_indication::PictureLossIndication,
        receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate,
    },
    rtp::codec::{h264::H264Packet, vp8::Vp8Packet},
    rtp_transceiver::{
        RTCRtpTransceiverDirection, RTCRtpTransceiverInit,
        rtp_sender::{RTCRtpCodec, RTCRtpCodecParameters},
    },
    sansio::Protocol,
    shared::error::{Error, Result as RtpResult},
};
use std::collections::VecDeque;
use webrtc::media_stream::track_local::TrackLocal;

const AUDIO: u8 = 100;
const VIDEO: u8 = 105;
const SSRC: u32 = 4321;

/// What RoomKit asks of the sender of a track.
#[derive(Debug, PartialEq)]
enum Request {
    Keyframe(u32),
    Limit(f32),
}
struct Requests {
    seen: mpsc::UnboundedSender<Request>,
    inbound: VecDeque<TaggedPacket>,
    outbound: VecDeque<TaggedPacket>,
}
impl Protocol<TaggedPacket, TaggedPacket, ()> for Requests {
    type Rout = TaggedPacket;
    type Wout = TaggedPacket;
    type Eout = ();
    type Error = Error;
    type Time = Instant;
    fn handle_read(&mut self, message: TaggedPacket) -> RtpResult<()> {
        if let Packet::Rtcp(packets) = &message.message.packet {
            for packet in packets {
                let packet = packet.as_any();
                if let Some(request) = packet.downcast_ref::<PictureLossIndication>() {
                    drop(self.seen.send(Request::Keyframe(request.media_ssrc)));
                }
                if let Some(limit) = packet.downcast_ref::<ReceiverEstimatedMaximumBitrate>() {
                    drop(self.seen.send(Request::Limit(limit.bitrate)));
                }
            }
        }
        self.inbound.push_back(message);
        Ok(())
    }
    fn poll_read(&mut self) -> Option<Self::Rout> {
        self.inbound.pop_front()
    }
    fn handle_write(&mut self, message: TaggedPacket) -> RtpResult<()> {
        self.outbound.push_back(message);
        Ok(())
    }
    fn poll_write(&mut self) -> Option<Self::Wout> {
        self.outbound.pop_front()
    }
}
impl Interceptor for Requests {
    fn bind_local_stream(&mut self, _: &StreamInfo) {}
    fn unbind_local_stream(&mut self, _: &StreamInfo) {}
    fn bind_remote_stream(&mut self, _: &StreamInfo) {}
    fn unbind_remote_stream(&mut self, _: &StreamInfo) {}
}

struct Caller {
    pc: Arc<dyn PeerConnection>,
    /// The sender of each video section. The SSRC follows its place.
    films: Vec<Option<Arc<TrackLocalStaticSample>>>,
    tracks: mpsc::UnboundedReceiver<Arc<dyn TrackRemote>>,
    requests: mpsc::UnboundedReceiver<Request>,
    offer: String,
}

fn parameters(codec: VideoCodec) -> RTCRtpCodecParameters {
    let (mime_type, sdp_fmtp_line) = match codec {
        VideoCodec::Vp8 => ("video/VP8", ""),
        VideoCodec::H264 => (
            "video/H264",
            "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f",
        ),
    };
    RTCRtpCodecParameters {
        rtp_codec: RTCRtpCodec {
            mime_type: mime_type.into(),
            clock_rate: 90_000,
            sdp_fmtp_line: sdp_fmtp_line.into(),
            ..Default::default()
        },
        payload_type: VIDEO,
    }
}

impl Caller {
    async fn dial(
        codec: VideoCodec,
        direction: RTCRtpTransceiverDirection,
    ) -> Result<Self, ChannelError> {
        Self::dial_sections(codec, &[direction]).await
    }

    async fn dial_sections(
        codec: VideoCodec,
        directions: &[RTCRtpTransceiverDirection],
    ) -> Result<Self, ChannelError> {
        let (sender, tracks) = mpsc::unbounded_channel();
        let handler = Arc::new(Client {
            gathered: watch::channel(false).0,
            tracks: sender,
        });
        let mut engine = MediaEngine::default();
        engine.register_codec(media::codec(AUDIO), RtpCodecKind::Audio)?;
        engine.register_codec(parameters(codec), RtpCodecKind::Video)?;
        let (seen, requests) = mpsc::unbounded_channel();
        let observer = Requests {
            seen,
            inbound: VecDeque::new(),
            outbound: VecDeque::new(),
        };
        let builder = PeerConnectionBuilder::new()
            .with_interceptor_registry(Registry::new().with(Slot::from(14_000), observer))
            .with_media_engine(engine)
            .with_handler(Arc::<Client>::clone(&handler))
            .with_udp_addrs(vec!["127.0.0.1:0"])
            .with_setting_engine(
                SettingEngineBuilder::default()
                    .with_multicast_dns_mode(rtc::ice::mdns::MulticastDnsMode::Disabled)
                    .with_include_loopback_candidate(true)
                    .build(),
            );
        let pc: Arc<dyn PeerConnection> = Arc::new(Box::pin(builder.build()).await?);
        pc.add_track(media::speaker(1234, AUDIO)?).await?;
        let mut films = Vec::new();
        for (ssrc, direction) in (SSRC..).zip(directions) {
            if *direction == RTCRtpTransceiverDirection::Recvonly {
                pc.add_transceiver_from_kind(
                    RtpCodecKind::Video,
                    Some(RTCRtpTransceiverInit {
                        direction: *direction,
                        ..Default::default()
                    }),
                )
                .await?;
                films.push(None);
                continue;
            }
            let track = display::track(&format!("film-{ssrc}"), ssrc, &parameters(codec));
            let track = Arc::new(TrackLocalStaticSample::new(
                Instant::now(),
                track.track().await,
            )?);
            pc.add_track(Arc::<TrackLocalStaticSample>::clone(&track))
                .await?;
            films.push(Some(track));
        }
        pc.set_local_description(pc.create_offer(None).await?)
            .await?;
        connection::signaled(&handler.gathered).await;
        let offer = pc.local_description().await.unwrap().sdp;
        Ok(Self {
            pc,
            films,
            tracks,
            requests,
            offer,
        })
    }

    async fn answered(&self, codecs: &[VideoCodec]) -> Result<Arc<WebRtcConnection>, ChannelError> {
        let config = WebRtcConfig {
            screen_share: true,
            ..config(codecs)
        };
        let (peer, answer) = WebRtcConnection::answer(self.offer.clone(), config).await?;
        self.pc
            .set_remote_description(RTCSessionDescription::answer(answer)?)
            .await?;
        Ok(peer)
    }

    /// Repeat pictures as a camera does, until dropped.
    fn film(&self, pictures: Vec<Bytes>) -> tokio::task::JoinHandle<()> {
        self.film_in(0, pictures)
    }
    fn film_in(&self, section: u32, pictures: Vec<Bytes>) -> tokio::task::JoinHandle<()> {
        let film = Arc::clone(self.films[section as usize].as_ref().unwrap());
        tokio::spawn(async move {
            for data in pictures.into_iter().cycle() {
                let sample = Sample {
                    data,
                    duration: Duration::from_millis(20),
                    ..Sample::new(Instant::now())
                };
                drop(film.write_sample(SSRC + section, VIDEO, &sample, &[]).await);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    }

    async fn display(&mut self, source: Source) -> Arc<dyn TrackRemote> {
        loop {
            let track = self.tracks.recv().await.unwrap();
            if track.track_id().await == source.name() {
                return track;
            }
        }
    }

    async fn requested(&mut self, accept: impl Fn(&Request) -> bool) {
        while !accept(&self.requests.recv().await.unwrap()) {}
    }
}

fn config(codecs: &[VideoCodec]) -> WebRtcConfig {
    WebRtcConfig {
        bind_address: ([127, 0, 0, 1], 0).into(),
        video_codecs: codecs.to_vec(),
        ..Default::default()
    }
}

/// Pictures larger than one packet: a 320 × 240 keyframe, then a delta.
fn vp8() -> Vec<Bytes> {
    let mut key = vec![0x10, 0, 0, 0x9d, 1, 0x2a, 0x40, 1, 0xf0, 0];
    key.extend((0..5000_u32).map(|n| n.to_le_bytes()[0]));
    vec![key.into(), Bytes::from(vec![0x11; 3000])]
}

fn h264() -> Vec<Bytes> {
    let mut key = vec![0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x0d, 0xda, 0x05, 0x07, 0xe4];
    key.extend([0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1, 0x65]);
    key.extend(vec![0x88; 5000]);
    let mut delta = vec![0, 0, 0, 1, 0x41];
    delta.extend(vec![0x9a; 3000]);
    vec![key.into(), delta.into()]
}

async fn within<T>(test: impl Future<Output = Result<T, ChannelError>>) -> Result<T, ChannelError> {
    tokio::time::timeout(Duration::from_secs(15), test).await?
}

type Seen = mpsc::UnboundedReceiver<(Arc<VideoSession>, VideoFrame)>;
fn watch_frames(backend: &Arc<dyn VideoBackend>) -> Seen {
    let (sender, frames) = mpsc::unbounded_channel();
    backend.on_video_received(Arc::new(move |session, frame| {
        drop(sender.send((session, frame)));
    }));
    frames
}

async fn check_camera(codec: VideoCodec, pictures: Vec<Bytes>, size: (u32, u32)) {
    within(async {
        let backend = WebRtcVoiceBackend::default();
        let mut frames = watch_frames(&backend.video());
        let (ended, mut endings) = mpsc::unbounded_channel();
        backend
            .video()
            .on_client_disconnected(Arc::new(move |s| drop(ended.send(s.id.clone()))));
        let mut caller = Caller::dial(codec, RTCRtpTransceiverDirection::Sendrecv).await?;
        let peer = caller.answered(&[codec]).await?;
        assert_eq!(peer.video_codec(), Some(codec));
        let call = session("alice");
        backend.attach(Arc::clone(&call), Arc::clone(&peer))?;
        let filming = caller.film(pictures.clone());
        let (camera, first) = frames.recv().await.unwrap();
        assert_eq!(camera.id, call.id);
        assert!(first.keyframe);
        assert_eq!(first.codec, codec.as_str());
        assert_eq!((first.width, first.height), size);
        assert_eq!(first.data, pictures[0]);
        let (_, second) = frames.recv().await.unwrap();
        assert!(!second.keyframe);
        assert_eq!(second.data, pictures[1]);
        assert_eq!(second.sequence, first.sequence + 1);
        let elapsed = second.timestamp_ms.unwrap() - first.timestamp_ms.unwrap();
        assert!((elapsed - 20.0).abs() < 0.1, "{elapsed}");
        filming.abort();

        // A delta cannot open the stream. The keyframe behind it does.
        let chunk = |n: usize, keyframe| {
            Ok(VideoChunk {
                data: pictures[n].clone(),
                codec: codec.as_str().into(),
                width: size.0,
                height: size.1,
                timestamp_ms: None,
                keyframe,
                is_final: false,
            })
        };
        let chunks = stream::iter([chunk(1, false), chunk(0, true), chunk(1, false)]);
        let output = VideoOutput::Stream(Box::pin(chunks));
        backend.video().send_video(&camera, output).await?;
        let screen = caller.display(Source::Camera).await;
        assert_eq!(picture(codec, &screen).await, pictures[0]);

        // Hanging up from the video side ends the whole call once.
        backend.video().disconnect(&camera).await?;
        assert_eq!(endings.recv().await.unwrap(), "alice");
        assert!(endings.try_recv().is_err());
        assert!(backend.peer(&call).is_none());
        assert!(backend.video().get_session("alice").is_none());
        caller.pc.close().await?;
        Ok(())
    })
    .await
    .unwrap();
}

async fn picture(codec: VideoCodec, screen: &Arc<dyn TrackRemote>) -> Bytes {
    let mut vp8 = SampleBuilder::new(64, Vp8Packet::default(), 90_000);
    let mut h264 = SampleBuilder::new(64, H264Packet::default(), 90_000);
    loop {
        if let Some(TrackRemoteEvent::OnRtpPacket(packet)) = screen.poll().await {
            let now = Instant::now();
            assert_eq!(packet.header.payload_type, VIDEO);
            let sample = if codec == VideoCodec::Vp8 {
                vp8.push(now, packet);
                vp8.pop(now)
            } else {
                h264.push(now, packet);
                h264.pop(now)
            };
            if let Some(sample) = sample {
                return sample.data;
            }
        }
    }
}

#[tokio::test]
async fn vp8_camera_and_display() {
    check_camera(VideoCodec::Vp8, vp8(), (320, 240)).await;
}

#[tokio::test]
async fn h264_camera_and_display() {
    check_camera(VideoCodec::H264, h264(), (320, 240)).await;
}

#[tokio::test]
async fn a_room_relays_video_between_browsers() -> Result<(), ChannelError> {
    within(async {
        let backend = Arc::new(WebRtcVoiceBackend::default());
        let kit = RoomKit::new(RoomKitOptions::default());
        let channel = AudioVideoChannel::new(
            "voice".parse()?,
            Arc::<WebRtcVoiceBackend>::clone(&backend),
            AudioVideoChannelOptions {
                video_bridge: Some(VideoBridgeConfig::default()),
                ..Default::default()
            },
        )?;
        kit.register_channel(framework_aware(channel.clone()))?;
        let room = kit.create_room(CreateRoomOptions::default()).await?;
        kit.attach_channel(
            &room.id,
            &channel.channel_id(),
            AttachChannelOptions::default(),
        )
        .await?;
        let mut callers = Vec::new();
        for name in ["alice", "bob"] {
            let caller =
                Caller::dial(VideoCodec::Vp8, RTCRtpTransceiverDirection::Sendrecv).await?;
            let peer = caller
                .answered(&[VideoCodec::H264, VideoCodec::Vp8])
                .await?;
            assert_eq!(peer.video_codec(), Some(VideoCodec::Vp8));
            let call = Arc::new(VoiceSession::new(
                name.into(),
                room.id.clone(),
                name.parse()?,
                channel.channel_id(),
                VoiceSessionOptions::default(),
            ));
            backend.attach(Arc::clone(&call), peer)?;
            let options = JoinOptions {
                session: Some(Arc::clone(&call)),
                ..Default::default()
            };
            kit.join(&room.id, &channel.channel_id(), options).await?;
            callers.push((caller, call));
        }
        let filming = callers[0].0.film(vp8());
        let screen = callers[1].0.display(Source::Camera).await;
        assert_eq!(picture(VideoCodec::Vp8, &screen).await, vp8()[0]);
        filming.abort();
        kit.leave(&callers[0].1).await?;
        assert!(backend.video().get_session("alice").is_none());
        assert!(backend.video().get_session("bob").is_some());
        kit.close().await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_participant_can_only_send_or_only_watch() -> Result<(), ChannelError> {
    within(async {
        let backend = WebRtcVoiceBackend::default();
        let mut frames = watch_frames(&backend.video());
        let sender = Caller::dial(VideoCodec::Vp8, RTCRtpTransceiverDirection::Sendrecv).await?;
        let offer = sender.offer.clone();
        // Rewrite the video section only. The audio stays bidirectional.
        let (head, video) = offer.split_once("m=video").unwrap();
        let offer = format!("{head}m=video{}", video.replace("sendrecv", "sendonly"));
        let (peer, answer) = WebRtcConnection::answer(offer, config(&[VideoCodec::Vp8])).await?;
        assert!(
            answer
                .split_once("m=video")
                .unwrap()
                .1
                .contains("a=recvonly")
        );
        sender
            .pc
            .set_remote_description(RTCSessionDescription::answer(answer)?)
            .await?;
        backend.attach(session("sender"), peer)?;
        let filming = sender.film(vp8());
        let (camera, _) = frames.recv().await.unwrap();
        filming.abort();
        let output = VideoOutput::Bytes(vp8()[0].clone());
        assert!(backend.video().send_video(&camera, output).await.is_err());

        let mut viewer =
            Caller::dial(VideoCodec::Vp8, RTCRtpTransceiverDirection::Recvonly).await?;
        let peer = viewer.answered(&[VideoCodec::Vp8]).await?;
        backend.attach(session("viewer"), peer)?;
        let display = backend.video().get_session("viewer").unwrap();
        for picture in vp8() {
            let output = VideoOutput::Bytes(picture);
            backend.video().send_video(&display, output).await?;
        }
        let screen = viewer.display(Source::Camera).await;
        assert_eq!(picture(VideoCodec::Vp8, &screen).await, vp8()[0]);
        backend.close().await?;
        assert!(backend.video().get_session("viewer").is_none());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn video_is_an_explicit_choice_of_the_host() -> Result<(), ChannelError> {
    within(async {
        let caller = Caller::dial(VideoCodec::Vp8, RTCRtpTransceiverDirection::Sendrecv).await?;
        let answer = async |offer: String, codecs: &[VideoCodec]| {
            WebRtcConnection::answer(offer, config(codecs)).await
        };
        let refused = answer(caller.offer.clone(), &[]).await.unwrap_err();
        assert!(refused.to_string().contains("does not accept video"));
        let refused = answer(caller.offer.clone(), &[VideoCodec::H264])
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("no accepted video codec"));
        // A second section needs its own consent.
        let both = [RTCRtpTransceiverDirection::Sendrecv; 2];
        let sharer = Caller::dial_sections(VideoCodec::Vp8, &both).await?;
        let refused = answer(sharer.offer, &[VideoCodec::Vp8]).await.unwrap_err();
        assert!(refused.to_string().contains("more video tracks"));
        // A disabled video section leaves an audio call.
        let (head, video) = caller.offer.split_once("m=video").unwrap();
        let disabled = format!("{head}m=video{}", video.replace("sendrecv", "inactive"));
        let (peer, _) = answer(disabled, &[]).await?;
        assert_eq!(peer.video_codec(), None);
        assert!(peer.available_bitrate().is_none());
        let backend = WebRtcVoiceBackend::default();
        backend.attach(session("audio"), peer)?;
        assert!(backend.video().get_session("audio").is_none());
        backend.close().await?;
        Ok(())
    })
    .await
}

/// Pictures that a screen share cannot be confused with: 640 × 480.
fn slides() -> Vec<Bytes> {
    let mut key = vec![0x10, 0, 0, 0x9d, 1, 0x2a, 0x80, 2, 0xe0, 1];
    key.extend(vec![7; 4000]);
    vec![key.into(), Bytes::from(vec![0x13; 2000])]
}

#[tokio::test]
async fn a_screen_share_beside_the_camera() -> Result<(), ChannelError> {
    within(async {
        let backend = WebRtcVoiceBackend::default();
        let mut cameras = watch_frames(&backend.video());
        let mut screens = watch_frames(&backend.screens());
        let both = [RTCRtpTransceiverDirection::Sendrecv; 2];
        let mut caller = Caller::dial_sections(VideoCodec::Vp8, &both).await?;
        let peer = caller.answered(&[VideoCodec::Vp8]).await?;
        let call = session("alice");
        backend.attach(Arc::clone(&call), peer)?;
        let share = backend.screen_session(&call).unwrap();
        assert_ne!(share.id, call.id);
        let films = [caller.film(vp8()), caller.film_in(1, slides())];
        let (camera, frame) = cameras.recv().await.unwrap();
        assert_eq!((camera.id.as_str(), frame.width), ("alice", 320));
        let (screen, frame) = screens.recv().await.unwrap();
        assert!(Arc::ptr_eq(&screen, &share));
        assert_eq!((frame.width, frame.data), (640, slides()[0].clone()));
        assert_eq!(frame.metadata[SOURCE], "screen");

        // Each direction of the second section works on its own.
        for picture in slides() {
            let output = VideoOutput::Bytes(picture);
            backend.screens().send_video(&share, output).await?;
        }
        let shown = caller.display(Source::Screen).await;
        assert_eq!(picture(VideoCodec::Vp8, &shown).await, slides()[0]);

        // Leaving the share keeps the call and its camera.
        backend.screens().disconnect(&share).await?;
        assert!(backend.screen_session(&call).is_none());
        assert!(backend.peer(&call).is_some());
        while cameras.try_recv().is_ok() {}
        while screens.try_recv().is_ok() {}
        cameras.recv().await.unwrap();
        cameras.recv().await.unwrap();
        assert!(screens.try_recv().is_err());
        for film in films {
            film.abort();
        }
        backend.close().await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_screen_share_without_a_camera() -> Result<(), ChannelError> {
    within(async {
        let backend = WebRtcVoiceBackend::default();
        let mut screens = watch_frames(&backend.screens());
        let both = [RTCRtpTransceiverDirection::Sendrecv; 2];
        let caller = Caller::dial_sections(VideoCodec::Vp8, &both).await?;
        let mut parts = caller.offer.split("m=video");
        let (head, camera, screen) = (parts.next(), parts.next(), parts.next());
        let offer = [
            head.unwrap().to_owned(),
            camera.unwrap().replace("sendrecv", "inactive"),
            screen.unwrap().replace("sendrecv", "sendonly"),
        ];
        let config = WebRtcConfig {
            screen_share: true,
            ..config(&[VideoCodec::Vp8])
        };
        let (peer, answer) = WebRtcConnection::answer(offer.join("m=video"), config).await?;
        let mut answered = answer.split("m=video").skip(1);
        assert!(answered.next().unwrap().contains("a=inactive"));
        assert!(answered.next().unwrap().contains("a=recvonly"));
        caller
            .pc
            .set_remote_description(RTCSessionDescription::answer(answer)?)
            .await?;
        let call = session("alice");
        backend.attach(Arc::clone(&call), peer)?;
        assert!(backend.video().get_session("alice").is_none());
        let share = backend.screen_session(&call).unwrap();
        let film = caller.film_in(1, slides());
        let (screen, _) = screens.recv().await.unwrap();
        assert!(Arc::ptr_eq(&screen, &share));
        let output = VideoOutput::Bytes(slides()[0].clone());
        assert!(backend.screens().send_video(&share, output).await.is_err());
        film.abort();
        backend.close().await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_viewer_steers_the_source_of_a_shared_screen() -> Result<(), ChannelError> {
    within(async {
        let backend = Arc::new(WebRtcVoiceBackend::default());
        let kit = RoomKit::new(RoomKitOptions::default());
        let channel = VideoChannel::new(
            "screen".parse()?,
            backend.screens(),
            VideoChannelOptions {
                bridge: Some(VideoBridgeConfig {
                    keyframe_interval_s: 0.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        kit.register_channel(framework_aware(channel.clone()))?;
        let room = kit.create_room(CreateRoomOptions::default()).await?;
        let screen = channel.channel_id();
        kit.attach_channel(&room.id, &screen, AttachChannelOptions::default())
            .await?;
        let mut callers = Vec::new();
        for name in ["alice", "bob"] {
            let both = [RTCRtpTransceiverDirection::Sendrecv; 2];
            let caller = Caller::dial_sections(VideoCodec::Vp8, &both).await?;
            let peer = caller.answered(&[VideoCodec::Vp8]).await?;
            let call = session(name);
            backend.attach(Arc::clone(&call), Arc::clone(&peer))?;
            let options = VideoJoinOptions {
                session: backend.screen_session(&call),
                ..Default::default()
            };
            kit.join(&room.id, &screen, options).await?;
            callers.push((caller, peer, call));
        }
        let (mut viewer, path, _) = callers.pop().unwrap();
        let (mut sharer, _, call) = callers.pop().unwrap();
        let film = sharer.film_in(1, slides());
        let shown = viewer.display(Source::Screen).await;
        assert_eq!(picture(VideoCodec::Vp8, &shown).await, slides()[0]);

        // The bitrate of the source follows the path to its viewer.
        path.state.network.available.send_replace(700_000);
        let near = |limit: f32| (limit - 700_000.0).abs() < 7_000.0;
        sharer
            .requested(|r| matches!(r, Request::Limit(limit) if near(*limit)))
            .await;

        // The viewer's own keyframe request crosses the room, well before a periodic one.
        while sharer.requests.try_recv().is_ok() {}
        let asked = Instant::now();
        let ssrc = path.state.video(Source::Screen).unwrap().ssrc;
        shown
            .write_rtcp(vec![Box::new(PictureLossIndication {
                sender_ssrc: 0,
                media_ssrc: ssrc,
            })])
            .await?;
        sharer
            .requested(|r| *r == Request::Keyframe(SSRC + 1))
            .await;
        assert!(asked.elapsed() < Duration::from_secs(1));

        // Without a viewer the source is free again.
        viewer.pc.close().await?;
        path.close().await;
        sharer
            .requested(|r| matches!(r, Request::Limit(limit) if *limit > 50_000_000.0))
            .await;
        film.abort();
        assert!(backend.screen_session(&call).is_some());
        kit.close().await?;
        backend.close().await?;
        Ok(())
    })
    .await
}
