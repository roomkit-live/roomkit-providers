//! Both variants keep the original phone in charge of the whole call.
use super::{Config, Support};
use crate::{
    AudioChunk, AudioReceivedCallback, ChannelError, ChannelId, Digit, Metadata, ParticipantId,
    PortAllocator, Ready, RoomId, RtpVoiceBackend, RtpVoiceBackendOptions, SendDtmfOptions,
    Unsubscribe, VoiceAudio, VoiceBackend, VoiceCapability, VoiceFuture, VoiceSession,
};
use roomkit::video::{AudioVideoBackend, CallVideoBackend, VideoBackend};
use std::{fmt, ops::Deref, sync::Arc};

/// Combined call transport. All voice operations go through the same phone.
pub struct Combined<B> {
    phone: Arc<B>,
    ended: Arc<crate::Subscribers<Ready>>,
    facet: Arc<CallVideoBackend>,
    name: &'static str,
}

/// Standalone RTP calls with a parallel H.264 stream.
pub type RtpVideoBackend = Combined<RtpVoiceBackend>;

/// Video socket settings and the audio settings to use on each call.
#[derive(Clone, Debug)]
pub struct RtpVideoBackendOptions {
    /// The audio transport, including its own port allocator.
    pub voice: RtpVoiceBackendOptions,
    /// Interface and port for video. Zero selects an ephemeral port.
    pub video_local_addr: (String, u16),
    /// Destination unless the call supplies `video_remote_addr`.
    pub video_remote_addr: Option<(String, u16)>,
    /// H.264 RTP payload type.
    pub video_payload_type: u8,
    /// Video RTP clock in ticks per second.
    pub video_clock_rate: u32,
    /// Optional range for video RTP/RTCP socket pairs.
    pub video_port_allocator: Option<PortAllocator>,
}

impl Default for RtpVideoBackendOptions {
    fn default() -> Self {
        Self {
            voice: RtpVoiceBackendOptions::default(),
            video_local_addr: ("0.0.0.0".into(), 0),
            video_remote_addr: None,
            video_payload_type: 96,
            video_clock_rate: 90000,
            video_port_allocator: None,
        }
    }
}

impl RtpVideoBackend {
    /// Connect using audio and video port leases from an application allocator.
    /// Each supplied port replaces the local port for that leg only. The
    /// caller retains its lease until the call ends. None uses the configured binding.
    ///
    /// # Errors
    /// Fails if an explicit lease conflicts with a configured allocator, a
    /// port is zero or odd, or either socket pair cannot be opened.
    pub async fn connect_with_ports(
        &self,
        room: &RoomId,
        participant: &ParticipantId,
        channel: &ChannelId,
        metadata: Metadata,
        ports: (Option<u16>, Option<u16>),
    ) -> Result<Arc<VoiceSession>, ChannelError> {
        self.phone
            .connect_with_ports(room, participant, channel, metadata, ports)
            .await
    }

    /// Create a transport. Each connect binds both socket pairs before publishing the call.
    pub fn new(options: RtpVideoBackendOptions) -> Self {
        let phone = Arc::new(RtpVoiceBackend::new(options.voice.clone()));
        Self::with_video(&phone, &phone, Config::Direct(options), "RTP-AV")
    }
}

impl<B: VoiceBackend + 'static> Combined<B> {
    pub(crate) fn with_video(
        phone: &Arc<B>,
        rtp: &RtpVoiceBackend,
        config: Config,
        name: &'static str,
    ) -> Self {
        let owner: Arc<dyn VoiceBackend> = Arc::<B>::clone(phone);
        let support = rtp
            .video
            .get_or_init(|| Support::new(Arc::downgrade(&owner), config));
        Self {
            phone: Arc::clone(phone),
            ended: Arc::clone(&rtp.events.ended),
            facet: Arc::clone(&support.facet),
            name,
        }
    }
}

impl<B> Deref for Combined<B> {
    type Target = Arc<B>;
    fn deref(&self) -> &Self::Target {
        &self.phone
    }
}

impl<B: fmt::Debug> fmt::Debug for Combined<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple(self.name).field(&self.phone).finish()
    }
}

impl<B: VoiceBackend + 'static> AudioVideoBackend for Combined<B> {
    fn video(&self) -> Arc<dyn VideoBackend> {
        Arc::<CallVideoBackend>::clone(&self.facet)
    }
}

impl<B: VoiceBackend + 'static> VoiceBackend for Combined<B> {
    fn name(&self) -> &'static str {
        self.name
    }
    fn capabilities(&self) -> VoiceCapability {
        self.phone.capabilities()
    }
    fn connect<'a>(
        &'a self,
        room: &'a RoomId,
        participant: &'a ParticipantId,
        channel: &'a ChannelId,
        metadata: Option<Metadata>,
    ) -> VoiceFuture<'a, Arc<VoiceSession>> {
        self.phone.connect(room, participant, channel, metadata)
    }
    fn on_session_ready(&self, callback: Ready) -> Option<Unsubscribe> {
        self.phone.on_session_ready(callback)
    }
    fn on_audio_received(&self, callback: AudioReceivedCallback) -> Option<Unsubscribe> {
        self.phone.on_audio_received(callback)
    }
    fn on_dtmf_received(&self, callback: Digit) -> Option<Unsubscribe> {
        self.phone.on_dtmf_received(callback)
    }
    fn on_client_disconnected(&self, callback: Ready) -> Option<Unsubscribe> {
        // Media teardown is common to a local hangup, a remote BYE and close.
        Some(self.ended.add(callback))
    }
    fn get_session(&self, id: &str) -> Option<Arc<VoiceSession>> {
        self.phone.get_session(id)
    }
    fn list_sessions(&self, room: &RoomId) -> Vec<Arc<VoiceSession>> {
        self.phone.list_sessions(room)
    }
    fn send_dtmf(
        &self,
        session: &VoiceSession,
        digit: char,
        options: SendDtmfOptions,
    ) -> Result<(), ChannelError> {
        self.phone.send_dtmf(session, digit, options)
    }
    fn send_audio_sync(
        self: Arc<Self>,
        session: Arc<VoiceSession>,
        chunk: AudioChunk,
    ) -> Result<(), ChannelError> {
        Arc::clone(&self.phone).send_audio_sync(session, chunk)
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        self.phone.send_audio(session, audio)
    }
    fn is_playing(&self, s: &VoiceSession) -> bool {
        self.phone.is_playing(s)
    }
    fn interrupt(&self, s: &VoiceSession) {
        self.phone.interrupt(s);
    }
    fn cancel_audio<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a, bool> {
        self.phone.cancel_audio(s)
    }
    fn wait_playback<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a, bool> {
        self.phone.wait_playback(s)
    }
    fn end_of_response(&self, s: &VoiceSession) {
        self.phone.end_of_response(s);
    }
    fn disconnect<'a>(&'a self, s: &'a VoiceSession) -> VoiceFuture<'a> {
        self.phone.disconnect(s)
    }
    fn close(&self) -> VoiceFuture<'_> {
        self.phone.close()
    }
}
