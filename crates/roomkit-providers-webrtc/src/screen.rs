//! Screen shares: a second video track per call, with its own sessions and channel.
use super::{Inner, call::Output, connection::WebRtcConnection, lock, video::Source};
use roomkit::{
    ChannelError,
    model::RoomId,
    video::{
        VideoBackend, VideoCapability, VideoDisconnectCallback, VideoFrame, VideoFuture,
        VideoOutput, VideoReceivedCallback, VideoSession, VideoSessionReadyCallback,
        VideoSessionState,
    },
    voice::VoiceSession,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

/// The screen shares of the transport's calls, for a [`roomkit::video::VideoChannel`].
/// Leaving a share does not hang up its call.
pub(super) struct Screens {
    output: Arc<Output>,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    shares: HashMap<String, Share>,
    received: Option<VideoReceivedCallback>,
    taps: Vec<VideoReceivedCallback>,
    ready: Vec<VideoSessionReadyCallback>,
    ended: Vec<VideoDisconnectCallback>,
}
struct Share {
    session: Arc<VideoSession>,
    call: Weak<VoiceSession>,
    peer: Weak<WebRtcConnection>,
}
impl State {
    fn share(&self, session: &VideoSession) -> Option<&Share> {
        self.shares
            .get(&session.id)
            .filter(|share| std::ptr::eq(share.session.as_ref(), session))
    }
}

impl Screens {
    pub(super) fn new(inner: Weak<Inner>) -> Self {
        Self {
            output: Arc::new(Output(inner, Source::Screen)),
            state: Mutex::default(),
        }
    }
    pub(super) fn add(
        &self,
        call: &Arc<VoiceSession>,
        peer: &Arc<WebRtcConnection>,
        session: Arc<VideoSession>,
    ) -> Result<(), ChannelError> {
        let mut state = lock(&self.state);
        if state.shares.contains_key(&session.id) {
            return Err("call already has a screen share".into());
        }
        let share = Share {
            session,
            call: Arc::downgrade(call),
            peer: Arc::downgrade(peer),
        };
        state.shares.insert(share.session.id.clone(), share);
        Ok(())
    }
    pub(super) fn of(&self, call: &VoiceSession) -> Option<Arc<VideoSession>> {
        lock(&self.state)
            .shares
            .values()
            .find(|share| std::ptr::eq(share.call.as_ptr(), call))
            .map(|share| Arc::clone(&share.session))
    }
    pub(super) fn ready(&self, session: &Arc<VideoSession>) {
        let callbacks = {
            let state = lock(&self.state);
            if state.share(session).is_none() {
                return;
            }
            state.ready.clone()
        };
        for callback in callbacks {
            callback(Arc::clone(session));
        }
    }
    pub(super) fn deliver(&self, session: &Arc<VideoSession>, frame: &VideoFrame) {
        let callbacks: Vec<_> = {
            let state = lock(&self.state);
            if state.share(session).is_none() {
                return;
            }
            state.received.iter().chain(&state.taps).cloned().collect()
        };
        for callback in callbacks {
            callback(Arc::clone(session), frame.clone());
        }
    }
    pub(super) fn ended(&self, session: &VideoSession) {
        let (share, callbacks) = {
            let mut state = lock(&self.state);
            if state.share(session).is_none() {
                return;
            }
            let Some(share) = state.shares.remove(&session.id) else {
                return;
            };
            (share, state.ended.clone())
        };
        session.state.send_replace(VideoSessionState::Ended);
        for callback in callbacks {
            callback(Arc::clone(&share.session));
        }
    }
}

impl VideoBackend for Screens {
    fn name(&self) -> &'static str {
        "WebRTC screen share"
    }
    fn disconnect<'a>(&'a self, session: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(async move {
            self.ended(session);
            Ok(())
        })
    }
    fn send_video<'a>(&'a self, session: &'a VideoSession, video: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async move {
            let peer = lock(&self.state)
                .share(session)
                .and_then(|share| share.peer.upgrade())
                .ok_or("screen share is disconnected")?;
            self.output.send(&peer, video).await
        })
    }
    fn send_video_sync(self: Arc<Self>, session: Arc<VideoSession>, frame: VideoFrame) {
        let peer = lock(&self.state)
            .share(&session)
            .and_then(|share| share.peer.upgrade());
        if let Some(peer) = peer {
            self.output.relay(&peer, &session, frame);
        }
    }
    fn request_keyframe(&self, session: &VideoSession) {
        let peer = lock(&self.state)
            .share(session)
            .and_then(|share| share.peer.upgrade());
        if let Some(peer) = peer {
            self.output.refresh(&peer);
        }
    }
    fn get_session(&self, id: &str) -> Option<Arc<VideoSession>> {
        lock(&self.state)
            .shares
            .get(id)
            .map(|share| Arc::clone(&share.session))
    }
    fn list_sessions(&self, room: &RoomId) -> Vec<Arc<VideoSession>> {
        lock(&self.state)
            .shares
            .values()
            .filter(|share| share.session.room_id == *room)
            .map(|share| Arc::clone(&share.session))
            .collect()
    }
    fn capabilities(&self) -> VideoCapability {
        VideoCapability::SCREEN_SHARE | VideoCapability::BANDWIDTH_ESTIMATION
    }
    fn on_video_received(&self, callback: VideoReceivedCallback) {
        lock(&self.state).received = Some(callback);
    }
    fn add_video_tap(&self, callback: VideoReceivedCallback) {
        lock(&self.state).taps.push(callback);
    }
    fn on_session_ready(&self, callback: VideoSessionReadyCallback) {
        lock(&self.state).ready.push(callback);
    }
    fn on_client_disconnected(&self, callback: VideoDisconnectCallback) {
        lock(&self.state).ended.push(callback);
    }
}
