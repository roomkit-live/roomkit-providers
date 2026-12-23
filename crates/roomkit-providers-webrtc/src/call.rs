//! The video facet of the transport's calls. Its links back to the transport are weak.
use super::{
    Inner, WebRtcVoiceBackend,
    connection::WebRtcConnection,
    lock,
    video::{CALL, SOURCE, Source},
};
use roomkit::{
    ChannelError,
    video::{
        AudioVideoBackend, CallVideoBackend, VideoBackend, VideoCapability, VideoFrame,
        VideoFuture, VideoOutput, VideoSession, VideoSessionOptions, VideoSessionState,
    },
    voice::{VoiceAudio, VoiceBackend, VoiceFuture, VoiceSession},
};
use std::{
    sync::{Arc, Weak},
    time::Instant,
};

impl AudioVideoBackend for WebRtcVoiceBackend {
    fn video(&self) -> Arc<dyn VideoBackend> {
        Arc::<CallVideoBackend>::clone(&self.0.facet)
    }
}

/// Hang up a call from its video side.
pub(super) struct Owner(pub(super) Weak<Inner>);
impl Owner {
    fn transport(&self) -> Result<WebRtcVoiceBackend, ChannelError> {
        let inner = self.0.upgrade().ok_or("WebRTC transport is closed")?;
        Ok(WebRtcVoiceBackend(inner))
    }
}
impl VoiceBackend for Owner {
    fn name(&self) -> &'static str {
        super::NAME
    }
    fn send_audio<'a>(
        &'a self,
        session: &'a VoiceSession,
        audio: VoiceAudio<'a>,
    ) -> VoiceFuture<'a> {
        Box::pin(async move { self.transport()?.send_audio(session, audio).await })
    }
    fn disconnect<'a>(&'a self, session: &'a VoiceSession) -> VoiceFuture<'a> {
        Box::pin(async move { self.transport()?.disconnect(session).await })
    }
}

/// The send and keyframe operations of the calls' camera or screen sections.
pub(super) struct Output(pub(super) Weak<Inner>, pub(super) Source);
impl Output {
    fn call(&self, id: &str) -> Option<Arc<WebRtcConnection>> {
        lock(&self.0.upgrade()?.registry)
            .participants
            .get(id)
            .map(|participant| Arc::clone(&participant.connection))
    }
    pub(super) async fn send(
        &self,
        peer: &WebRtcConnection,
        output: VideoOutput,
    ) -> Result<(), ChannelError> {
        let video = peer.state.video(self.1).ok_or("call has no such video")?;
        let display = video.display.as_ref();
        display
            .ok_or("the participant does not receive video")?
            .send(&peer.state, video, output)
            .await
    }
    pub(super) fn relay(&self, peer: &WebRtcConnection, to: &VideoSession, frame: VideoFrame) {
        let Some(video) = peer.state.video(self.1) else {
            return;
        };
        let Some(display) = &video.display else {
            return;
        };
        let origin = |key: &str| frame.metadata.get(key)?.as_str();
        // The encoder of a relayed picture is another participant's browser.
        if let Some(from) = origin(CALL).and_then(|id| self.call(id)) {
            let source = if origin(SOURCE) == Some(Source::Screen.name()) {
                Source::Screen
            } else {
                Source::Camera
            };
            let available = *peer.state.network.available.borrow();
            from.state
                .network
                .watched(&to.id, available, Instant::now());
            video.follow(&from.state, source);
        }
        display.relay(video, frame);
    }
    pub(super) fn refresh(&self, peer: &WebRtcConnection) {
        if let Some(video) = peer.state.video(self.1) {
            video.refresh.notify_one();
        }
    }
}
impl VideoBackend for Output {
    fn name(&self) -> &'static str {
        super::NAME
    }
    fn disconnect<'a>(&'a self, session: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(async move {
            if let Some(peer) = self.call(&session.id) {
                peer.close().await;
            }
            Ok(())
        })
    }
    fn send_video<'a>(&'a self, session: &'a VideoSession, video: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async move {
            let peer = self
                .call(&session.id)
                .ok_or("WebRTC session is disconnected")?;
            self.send(&peer, video).await
        })
    }
    fn send_video_sync(self: Arc<Self>, session: Arc<VideoSession>, frame: VideoFrame) {
        if let Some(peer) = self.call(&session.id) {
            self.relay(&peer, &session, frame);
        }
    }
    fn request_keyframe(&self, session: &VideoSession) {
        if let Some(peer) = self.call(&session.id) {
            self.refresh(&peer);
        }
    }
    fn capabilities(&self) -> VideoCapability {
        VideoCapability::BANDWIDTH_ESTIMATION
    }
}

/// Describe a video section of a call. The camera shares the identity of the voice session.
pub(super) fn session(call: &VoiceSession, source: Source, codec: &str) -> Arc<VideoSession> {
    let id = match source {
        Source::Camera => call.id.clone(),
        Source::Screen => format!("{}:screen", call.id),
    };
    Arc::new(VideoSession::new(
        id,
        call.room_id.clone(),
        call.participant_id.clone(),
        call.channel_id.clone(),
        VideoSessionOptions {
            state: VideoSessionState::Active,
            metadata: [
                ("backend".into(), super::NAME.into()),
                ("codec".into(), codec.into()),
                ("source".into(), source.name().into()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        },
    ))
}
