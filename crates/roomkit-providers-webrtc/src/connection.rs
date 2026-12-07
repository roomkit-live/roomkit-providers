//! An application-owned peer from the authenticated offer through hangup.
use super::{Inner, lock, media, playback::Playback, signaling::Offer};
use futures_util::FutureExt;
use roomkit::{ChannelError, voice::VoiceSession};
use rtc::rtp_transceiver::rtp_sender::RtpCodecKind;
use std::panic::AssertUnwindSafe;
use std::{
    fmt,
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex, Weak, atomic::AtomicBool},
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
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
}
impl Default for WebRtcConfig {
    fn default() -> Self {
        Self {
            bind_address: ([0, 0, 0, 0], 0).into(),
            ice_servers: Vec::new(),
            relay_only: false,
            connect_timeout: Duration::from_secs(30),
        }
    }
}
impl fmt::Debug for WebRtcConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebRtcConfig")
            .field("bind_address", &self.bind_address)
            .field("relay_only", &self.relay_only)
            .field("connect_timeout", &self.connect_timeout)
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
}
pub(super) async fn signaled(signal: &watch::Sender<bool>) {
    let mut rx = signal.subscribe();
    drop(rx.wait_for(|set| *set).await);
}

impl State {
    pub(super) async fn connected(&self) -> Result<(), ChannelError> {
        tokio::select! { biased; () = signaled(&self.stopping) => Err("WebRTC peer closed".into()), () = signaled(&self.ready) => Ok(()) }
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
        let offer = Offer::parse(sdp)?;
        let (tx, rx) = mpsc::channel(64);
        let state = Arc::new(State {
            binding: Mutex::default(),
            playback: Playback::default(),
            muted: AtomicBool::new(false),
            ready: watch::channel(false).0,
            gathered: watch::channel(false).0,
            stopping: watch::channel(false).0,
            done: watch::channel(false).0,
            notices: offer.messages.then_some(tx),
        });
        let mut engine = MediaEngine::default();
        engine.register_codec(media::codec(offer.payload), RtpCodecKind::Audio)?;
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
            .with_data_channel_send_buffer_limit(256 * 1024)
            .with_udp_addrs(vec![config.bind_address]);
        let pc = Box::pin(builder.build())
            .await
            .map_err(|_| "WebRTC peer setup failed")?;
        let peer = Arc::new(Self {
            pc: Arc::new(pc),
            state,
        });
        peer.supervise();
        let answer = tokio::time::timeout(timeout, peer.negotiate(offer)).await??;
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

    async fn negotiate(&self, offer: Offer) -> Result<String, ChannelError> {
        let ssrc = Uuid::new_v4().as_fields().0.max(1);
        let track = media::speaker(ssrc, offer.payload)?;
        self.pc
            .set_remote_description(offer.remote)
            .await
            .map_err(|_| "remote WebRTC SDP rejected")?;
        self.pc
            .add_track(Arc::<TrackLocalStaticSample>::clone(&track))
            .await?;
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
