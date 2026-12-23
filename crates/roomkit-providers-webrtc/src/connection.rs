//! An application-owned peer from the authenticated offer through hangup.
use super::{
    Inner,
    codec::VideoCodec,
    display, lock, media,
    network::{self, Network},
    playback::Playback,
    signaling::Offer,
    video::{self, Source, Video},
};
use futures_util::FutureExt;
use roomkit::{ChannelError, voice::VoiceSession};
use rtc::{interceptor::Registry, rtp_transceiver::rtp_sender::RtpCodecKind};
use std::panic::AssertUnwindSafe;
use std::{
    fmt,
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock, Weak, atomic::AtomicBool},
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use webrtc::media_stream::{
    track_local::{static_rtp::TrackLocalStaticRTP, static_sample::TrackLocalStaticSample},
    track_remote::TrackRemote,
};
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, RTCConfigurationBuilder,
    RTCIceTransportPolicy, SettingEngineBuilder,
};
pub use webrtc::peer_connection::{RTCIceCandidateInit, RTCIceServer};

/// Per-offer ICE configuration. Supply fresh TURN credentials when needed.
#[derive(Clone)]
pub struct WebRtcConfig {
    /// UDP address for the media socket. Use loopback for local-only calls.
    pub bind_address: SocketAddr,
    /// STUN and TURN servers selected by the host.
    pub ice_servers: Vec<RTCIceServer>,
    /// Only advertise relay candidates.
    pub relay_only: bool,
    /// Maximum time to gather candidates, then to establish the answered call.
    pub connect_timeout: Duration,
    /// Video codecs to accept, in order of preference. The default refuses offers with video.
    pub video_codecs: Vec<VideoCodec>,
    /// Accept a second video section, for a screen share beside the camera.
    pub screen_share: bool,
}
impl Default for WebRtcConfig {
    fn default() -> Self {
        Self {
            bind_address: ([0, 0, 0, 0], 0).into(),
            ice_servers: Vec::new(),
            relay_only: false,
            connect_timeout: Duration::from_secs(30),
            video_codecs: Vec::new(),
            screen_share: false,
        }
    }
}
impl fmt::Debug for WebRtcConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebRtcConfig")
            .field("bind_address", &self.bind_address)
            .field("relay_only", &self.relay_only)
            .field("connect_timeout", &self.connect_timeout)
            .field("video_codecs", &self.video_codecs)
            .field("screen_share", &self.screen_share)
            .finish_non_exhaustive()
    }
}

type Binding = (Arc<VoiceSession>, Weak<Inner>);
pub(super) struct State {
    pub(super) binding: Mutex<Option<Binding>>,
    pub(super) playback: Playback,
    pub(super) muted: AtomicBool,
    pub(super) ready: watch::Sender<bool>,
    pub(super) gathered: watch::Sender<bool>,
    pub(super) stopping: watch::Sender<bool>,
    done: watch::Sender<bool>,
    pub(super) notices: Option<mpsc::Sender<String>>,
    pub(super) videos: Vec<Video>,
    pub(super) network: Network,
    /// The offered video sections by their identification, to recognize inbound tracks.
    sections: Vec<(String, Source)>,
    pc: OnceLock<Weak<dyn PeerConnection>>,
}
pub(super) async fn signaled(signal: &watch::Sender<bool>) {
    let mut rx = signal.subscribe();
    drop(rx.wait_for(|set| *set).await);
}

impl State {
    pub(super) async fn connected(&self) -> Result<(), ChannelError> {
        tokio::select! { biased; () = signaled(&self.stopping) => Err("WebRTC peer closed".into()), () = signaled(&self.ready) => Ok(()) }
    }
    pub(super) fn video(&self, source: Source) -> Option<&Video> {
        self.videos.iter().find(|video| video.source == source)
    }
    /// The participant cannot decode one of its outbound tracks.
    pub(super) fn keyframe_requested(&self, ssrc: u32) {
        if let Some(video) = self.videos.iter().find(|video| video.ssrc == ssrc) {
            video.keyframe_requested();
        }
    }
    /// The offered section that an inbound video track belongs to.
    pub(super) async fn section(&self, track: &Arc<dyn TrackRemote>) -> Option<&Video> {
        for transceiver in self.pc.get()?.upgrade()?.get_transceivers().await {
            if let Ok(Some(receiver)) = transceiver.receiver().await
                && Arc::ptr_eq(receiver.track(), track)
            {
                let mid = transceiver.mid().await.ok()??;
                let (_, source) = self.sections.iter().find(|(section, _)| *section == mid)?;
                return self.video(*source);
            }
        }
        None
    }
    pub(super) fn stop(&self) {
        self.stopping.send_replace(true);
    }
    pub(super) async fn run(&self, task: impl Future<Output = Result<(), ChannelError>>) {
        tokio::select! {
            biased;
            () = signaled(&self.stopping) => (),
            _ = AssertUnwindSafe(task).catch_unwind() => self.stop(),
        }
    }
}

/// One negotiated participant. Retain the handle to add authorized ICE candidates or await hangup.
pub struct WebRtcConnection {
    pub(super) state: Arc<State>,
    pc: Arc<dyn PeerConnection>,
}
impl fmt::Debug for WebRtcConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebRtcConnection").finish_non_exhaustive()
    }
}
impl Drop for WebRtcConnection {
    fn drop(&mut self) {
        self.state.stop();
    }
}
impl WebRtcConnection {
    /// Answer one authenticated browser offer. Returns the handle and answer SDP with ICE candidates.
    /// The host authorizes the caller before invoking this method.
    ///
    /// # Errors
    /// A malformed or unsupported offer, invalid ICE configuration, or failed negotiation.
    pub async fn answer(
        sdp: String,
        config: WebRtcConfig,
    ) -> Result<(Arc<Self>, String), ChannelError> {
        let offer = Offer::parse(sdp, &config.video_codecs, config.screen_share)?;
        let (tx, rx) = mpsc::channel(64);
        let mut videos = Vec::new();
        let mut displays = Vec::new();
        let mut sections = Vec::new();
        if let Some(video) = &offer.video {
            for section in &video.sections {
                sections.push((section.mid.clone(), section.source));
                let pictures = section.active.then(|| {
                    let (video, pictures) =
                        Video::new(section.source, video.codec, section.receives);
                    videos.push(video);
                    pictures
                });
                displays.push((section.source, pictures.flatten()));
            }
        }
        let state = Arc::new(State {
            binding: Mutex::default(),
            playback: Playback::default(),
            muted: AtomicBool::new(false),
            ready: watch::channel(false).0,
            gathered: watch::channel(false).0,
            stopping: watch::channel(false).0,
            done: watch::channel(false).0,
            notices: offer.messages.then_some(tx),
            videos,
            network: Network::default(),
            sections,
            pc: OnceLock::new(),
        });
        let mut engine = MediaEngine::default();
        engine.register_codec(media::codec(offer.payload), RtpCodecKind::Audio)?;
        let mut feedback = Registry::new();
        if let Some(video) = &offer.video {
            engine.register_codec(video.parameters.clone(), RtpCodecKind::Video)?;
            if let Some(retransmission) = &video.retransmission {
                engine.register_codec(retransmission.clone(), RtpCodecKind::Video)?;
            }
            feedback = network::feedback(&state, &mut engine)?;
        }
        let timeout = config.connect_timeout;
        let mut settings = SettingEngineBuilder::default();
        if config.bind_address.ip().is_loopback() {
            // A loopback-only network namespace has no multicast interface to join.
            settings = settings
                .with_include_loopback_candidate(true)
                .with_multicast_dns_mode(rtc::ice::mdns::MulticastDnsMode::Disabled);
        }
        let builder = PeerConnectionBuilder::new()
            .with_handler(Arc::new(super::events::Events::new(&state, rx)))
            .with_configuration(
                RTCConfigurationBuilder::default()
                    .with_ice_servers(config.ice_servers)
                    .with_ice_transport_policy(if config.relay_only {
                        RTCIceTransportPolicy::Relay
                    } else {
                        RTCIceTransportPolicy::All
                    })
                    .build(),
            )
            .with_setting_engine(settings.build())
            .with_media_engine(engine)
            .with_interceptor_registry(feedback)
            .with_data_channel_send_buffer_limit(256 * 1024)
            .with_udp_addrs(vec![config.bind_address]);
        let pc = Box::pin(builder.build())
            .await
            .map_err(|_| "WebRTC peer setup failed")?;
        let pc: Arc<dyn PeerConnection> = Arc::new(pc);
        drop(state.pc.set(Arc::downgrade(&pc)));
        let peer = Arc::new(Self { state, pc });
        peer.supervise();
        let answer = tokio::time::timeout(timeout, peer.negotiate(offer, displays)).await??;
        let state = Arc::clone(&peer.state);
        tokio::spawn(async move {
            if tokio::time::timeout(timeout, state.connected())
                .await
                .is_err()
            {
                state.stop();
            }
        });
        Ok((peer, answer))
    }

    async fn negotiate(
        &self,
        offer: Offer,
        displays: Vec<(Source, Option<mpsc::Receiver<display::Picture>>)>,
    ) -> Result<String, ChannelError> {
        let ssrc = Uuid::new_v4().as_fields().0.max(1);
        let track = media::speaker(ssrc, offer.payload)?;
        self.pc
            .set_remote_description(offer.remote)
            .await
            .map_err(|_| "remote WebRTC SDP rejected")?;
        self.pc
            .add_track(Arc::<TrackLocalStaticSample>::clone(&track))
            .await?;
        let mut screens = Vec::new();
        for (source, pictures) in displays {
            let Some(offered) = &offer.video else { break };
            let ssrc = self
                .state
                .video(source)
                .map_or_else(|| Uuid::new_v4().as_fields().0.max(1), |video| video.ssrc);
            // Tracks take the offered sections in order, so each section needs one.
            let track = display::track(source.name(), ssrc, &offered.parameters);
            self.pc
                .add_track(Arc::<TrackLocalStaticRTP>::clone(&track))
                .await?;
            if let Some(pictures) = pictures {
                screens.push((source, track, offered.parameters.clone(), pictures));
            }
        }
        let answer = self.pc.create_answer(None).await?;
        self.pc.set_local_description(answer).await?;
        tokio::select! {
            () = signaled(&self.state.gathered) => (),
            () = signaled(&self.state.stopping) => return Err("WebRTC peer closed during negotiation".into()),
        }
        let answer = self
            .pc
            .local_description()
            .await
            .ok_or("missing local WebRTC SDP")?;
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            state
                .run(media::play(&state, track, ssrc, offer.payload))
                .await;
        });
        for source in self.state.videos.iter().map(|video| video.source) {
            let state = Arc::clone(&self.state);
            tokio::spawn(async move {
                if let Some(video) = state.video(source) {
                    state.run(video::announce(&state, video)).await;
                }
            });
        }
        for (source, track, codec, pictures) in screens {
            let state = Arc::clone(&self.state);
            tokio::spawn(async move {
                if let Some(video) = state.video(source) {
                    state
                        .run(display::play(&state, video, track, codec, pictures))
                        .await;
                }
            });
        }
        Ok(answer.sdp)
    }

    fn supervise(&self) {
        let state = Arc::clone(&self.state);
        let pc = Arc::clone(&self.pc);
        tokio::spawn(async move {
            signaled(&state.stopping).await;
            state.playback.interrupt(true);
            drop(pc.close().await);
            let binding = lock(&state.binding).take();
            if let Some((session, transport)) = binding
                && let Some(inner) = transport.upgrade()
            {
                inner.remove(&session);
            }
            state.done.send_replace(true);
        });
    }

    /// Add a trickled ICE candidate from the authenticated owner of this handle.
    ///
    /// # Errors
    /// The candidate is malformed or the peer has closed.
    pub async fn add_ice_candidate(
        &self,
        candidate: RTCIceCandidateInit,
    ) -> Result<(), ChannelError> {
        if candidate.candidate.len() > 4096 || *self.state.stopping.borrow() {
            return Err("invalid candidate or closed WebRTC peer".into());
        }
        self.pc
            .add_ice_candidate(candidate)
            .await
            .map_err(|_| "WebRTC candidate rejected".into())
    }
    /// The codec of the call's video, or `None` for an audio call.
    pub fn video_codec(&self) -> Option<VideoCodec> {
        self.state.videos.first().map(|video| video.codec)
    }
    /// An estimate of what the path to the participant can carry, in bits per second. It covers
    /// audio and video, and starts at an assumed 2.5 Mbit/s. Keep the bitrate of a video encoder
    /// below it. `None` for an audio call, which has no estimate.
    ///
    /// The transport applies it by itself to video relayed from another of its calls.
    pub fn available_bitrate(&self) -> Option<watch::Receiver<u32>> {
        let network = &self.state.network;
        (!self.state.videos.is_empty()).then(|| network.available.subscribe())
    }
    /// Close this participant and release its media resources.
    pub async fn close(&self) {
        self.state.stop();
        self.closed().await;
    }
    /// Wait for local or remote hangup.
    pub async fn closed(&self) {
        signaled(&self.state.done).await;
    }
}
