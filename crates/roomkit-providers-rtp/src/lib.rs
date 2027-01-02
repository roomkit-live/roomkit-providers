//! RoomKit audio and video calls over UDP with RTP media and RTCP reports.
#![doc = include_str!("../README.md")]
mod callbacks;
mod media;
mod playback;
#[cfg(feature = "sip")]
pub mod sip;
mod transport;
mod video;
pub use video::{RtpVideoBackend, RtpVideoBackendOptions};

use callbacks::Subscribers;
use media::Transport;
use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    voice::{
        AudioChunk, AudioReceivedCallback, DtmfEvent, SendDtmfOptions, VoiceAudio, VoiceBackend,
        VoiceCapability, VoiceFuture, VoiceSession, VoiceSessionOptions, VoiceSessionState,
    },
};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::task::JoinHandle;
pub use transport::{PortAllocator, RtpVoiceBackendOptions};
use uuid::Uuid;

type Ready = Arc<dyn Fn(Arc<VoiceSession>) + Send + Sync>;
type Digit = Arc<dyn Fn(Arc<VoiceSession>, DtmfEvent) + Send + Sync>;
type Unsubscribe = Box<dyn FnOnce() + Send>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Events {
    ready: Arc<Subscribers<Ready>>,
    ended: Arc<Subscribers<Ready>>,
    audio: Arc<Subscribers<AudioReceivedCallback>>,
    digits: Arc<Subscribers<Digit>>,
}

struct Call {
    session: Arc<VoiceSession>,
    transport: Arc<Transport>,
    playback: playback::Playback,
    video: Option<video::Track>,
    receiver: Mutex<Option<JoinHandle<()>>>,
}

impl Call {
    fn stop(&self) -> [Option<JoinHandle<()>>; 2] {
        self.playback.close();
        self.transport.close();
        let receiver = lock(&self.receiver).take();
        if let Some(task) = &receiver
            && Some(task.id()) != tokio::task::try_id()
        {
            task.abort();
        }
        drop(self.session.set_state(VoiceSessionState::Ended));
        [receiver, self.video.as_ref().and_then(video::Track::stop)]
    }

    async fn disconnect(&self) {
        for task in self.stop().into_iter().flatten() {
            if Some(task.id()) != tokio::task::try_id() {
                drop(task.await);
            }
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        drop(self.stop());
    }
}

/// An independent UDP transport per participant, without SIP signaling.
#[derive(Default)]
pub struct RtpVoiceBackend {
    options: RtpVoiceBackendOptions,
    video: std::sync::OnceLock<video::Support>,
    calls: Mutex<BTreeMap<String, Arc<Call>>>,
    events: Arc<Events>,
}

impl fmt::Debug for RtpVoiceBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RtpVoiceBackend")
            .field("sessions", &lock(&self.calls).len())
            .finish_non_exhaustive()
    }
}

impl RtpVoiceBackend {
    /// Use these settings for each new session. A remote address can also
    /// be supplied in the session's `remote_addr` metadata.
    pub fn new(options: RtpVoiceBackendOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    fn call(&self, session: &VoiceSession) -> Option<Arc<Call>> {
        lock(&self.calls)
            .get(&session.id)
            .filter(|active| std::ptr::eq(active.session.as_ref(), session))
            .cloned()
    }

    /// Open the call with application-owned port leases. Use None for the
    /// configured allocator. A voice-only call has no video lease.
    ///
    /// # Errors
    /// Returns an error for invalid leases, socket failures or missing peers.
    pub async fn connect_with_ports(
        &self,
        room_id: &RoomId,
        participant_id: &ParticipantId,
        channel_id: &ChannelId,
        mut metadata: Metadata,
        ports: (Option<u16>, Option<u16>),
    ) -> Result<Arc<VoiceSession>, ChannelError> {
        let video = match self.video.get() {
            Some(support) => Some(support.direct(&mut metadata, ports.1).await?),
            None if ports.1.is_some() => return Err("unexpected video port".into()),
            None => None,
        };
        let (transport, receiver) = self.options.open(&mut metadata, ports.0).await?;
        let session = Arc::new(VoiceSession::new(
            Uuid::new_v4().to_string(),
            room_id.clone(),
            participant_id.clone(),
            channel_id.clone(),
            VoiceSessionOptions {
                metadata,
                state: VoiceSessionState::Active,
                ..VoiceSessionOptions::default()
            },
        ));
        self.install(session, transport, receiver, video, Vec::new())
    }

    fn install(
        &self,
        session: Arc<VoiceSession>,
        transport: Arc<Transport>,
        receiver: media::Receiver,
        pending: Option<video::Pending>,
        on_call: Vec<Ready>,
    ) -> Result<Arc<VoiceSession>, ChannelError> {
        receiver.init_loss(&session);
        let video = pending
            .map(|pending| {
                self.video
                    .get()
                    .ok_or("video is disabled")?
                    .attach(&session, pending)
            })
            .transpose()?;
        let call = Arc::new(Call {
            video,
            session: Arc::clone(&session),
            transport,
            playback: playback::Playback::default(),
            receiver: Mutex::default(),
        });
        // Keep early packets in the socket until routing and ready callbacks
        // have installed the session's listeners. Disconnect can still abort
        // the receiver while the application is binding the call.
        let (activate, attached) = tokio::sync::oneshot::channel();
        {
            let mut calls = lock(&self.calls);
            if calls.contains_key(&session.id) {
                return Err("RTP session ID is already in use".into());
            }
            calls.insert(session.id.clone(), Arc::clone(&call));
            let receive = receiver.run(Arc::clone(&session), Arc::clone(&self.events));
            *lock(&call.receiver) = Some(tokio::spawn(async move {
                if attached.await.is_ok() {
                    receive.await;
                }
            }));
        }
        for route in on_call {
            route(Arc::clone(&session));
        }
        for ready in self.events.ready.snapshot() {
            ready(Arc::clone(&session));
        }
        if let Some(video) = &call.video {
            video.ready();
        }
        let _ = activate.send(());
        Ok(session)
    }
}

impl VoiceBackend for RtpVoiceBackend {
    fn name(&self) -> &'static str {
        if self.video.get().is_some() {
            "RTP-AV"
        } else {
            "RTP"
        }
    }
    fn capabilities(&self) -> VoiceCapability {
        VoiceCapability::INTERRUPTION | VoiceCapability::DTMF_SIGNALING
    }
    fn connect<'a>(
        &'a self,
        room_id: &'a RoomId,
        participant_id: &'a ParticipantId,
        channel_id: &'a ChannelId,
        metadata: Option<Metadata>,
    ) -> VoiceFuture<'a, Arc<VoiceSession>> {
        Box::pin(self.connect_with_ports(
            room_id,
            participant_id,
            channel_id,
            metadata.unwrap_or_default(),
            (None, None),
        ))
    }
    fn on_session_ready(&self, callback: Ready) -> Option<Unsubscribe> {
        Some(self.events.ready.add(callback))
    }
    fn on_audio_received(&self, callback: AudioReceivedCallback) -> Option<Unsubscribe> {
        Some(self.events.audio.add(callback))
    }
    fn on_dtmf_received(&self, callback: Digit) -> Option<Unsubscribe> {
        Some(self.events.digits.add(callback))
    }
    fn get_session(&self, id: &str) -> Option<Arc<VoiceSession>> {
        lock(&self.calls)
            .get(id)
            .map(|call| Arc::clone(&call.session))
    }
    fn list_sessions(&self, room: &RoomId) -> Vec<Arc<VoiceSession>> {
        lock(&self.calls)
            .values()
            .filter(|call| &call.session.room_id == room)
            .map(|call| Arc::clone(&call.session))
            .collect()
    }
    fn send_dtmf(
        &self,
        session: &VoiceSession,
        digit: char,
        options: SendDtmfOptions,
    ) -> Result<(), ChannelError> {
        let call = self.call(session).ok_or("RTP session is not connected")?;
        call.transport.digit(digit, options.duration_ms)
    }
    fn send_audio_sync(
        self: Arc<Self>,
        session: Arc<VoiceSession>,
        chunk: AudioChunk,
    ) -> Result<(), ChannelError> {
        let call = self.call(&session).ok_or("RTP session is not connected")?;
        call.transport.audio(&chunk.data)
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move {
            let call = self.call(session).ok_or("RTP session is not connected")?;
            call.playback.send(&call.transport, audio).await
        })
    }
    fn is_playing(&self, session: &VoiceSession) -> bool {
        self.call(session)
            .is_some_and(|call| call.playback.active())
    }
    fn interrupt(&self, session: &VoiceSession) {
        if let Some(call) = self.call(session) {
            call.playback.cancel();
        }
    }
    fn cancel_audio<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a, bool> {
        Box::pin(async move {
            Ok(self
                .call(session)
                .is_some_and(|call| call.playback.cancel()))
        })
    }
    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move {
            let call = {
                let mut calls = lock(&self.calls);
                if !calls
                    .get(&session.id)
                    .is_some_and(|active| std::ptr::eq(active.session.as_ref(), session))
                {
                    return Ok(());
                }
                calls.remove(&session.id)
            };
            if let Some(call) = call {
                call.disconnect().await;
                for callback in self.events.ended.snapshot() {
                    callback(Arc::clone(&call.session));
                }
            }
            Ok(())
        })
    }
    fn close(&self) -> VoiceFuture<'_> {
        Box::pin(async move {
            let calls = std::mem::take(&mut *lock(&self.calls));
            for call in calls.into_values() {
                call.disconnect().await;
                for callback in self.events.ended.snapshot() {
                    callback(Arc::clone(&call.session));
                }
            }
            Ok(())
        })
    }
}
