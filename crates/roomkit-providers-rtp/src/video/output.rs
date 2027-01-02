//! A session ID may be reused after a hangup. A writer must also own the track.
use super::{Link, lock};
use futures_util::StreamExt;
use roomkit::video::{VideoBackend, VideoFrame, VideoFuture, VideoOutput, VideoSession};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

#[derive(Default)]
pub(super) struct Output(Mutex<HashMap<String, Weak<Link>>>);

impl Output {
    pub(super) fn add(&self, link: &Arc<Link>) {
        lock(&self.0).insert(link.session.id.clone(), Arc::downgrade(link));
    }
    pub(super) fn remove(&self, link: &Arc<Link>) {
        let mut map = lock(&self.0);
        if map
            .get(&link.session.id)
            .is_some_and(|l| std::ptr::eq(l.as_ptr(), link.as_ref()))
        {
            map.remove(&link.session.id);
        }
    }
    fn get(&self, session: &VideoSession) -> Option<Arc<Link>> {
        lock(&self.0)
            .get(&session.id)?
            .upgrade()
            .filter(|l| std::ptr::eq(l.session.as_ref(), session))
    }
}

impl VideoBackend for Output {
    fn name(&self) -> &'static str {
        "RTP video"
    }
    fn disconnect<'a>(&'a self, _: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(async { Err("only the call can end this video".into()) })
    }
    fn send_video<'a>(&'a self, session: &'a VideoSession, video: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async move {
            let link = self.get(session).ok_or("video call ended")?;
            match video {
                VideoOutput::Bytes(data) => link.wire.send(&data, None, false),
                VideoOutput::Stream(mut stream) => {
                    let mut state = session.state.subscribe();
                    loop {
                        tokio::select! {
                            biased;
                            _ = state.wait_for(|s| *s == super::VideoSessionState::Ended) => return Ok(()),
                            next = stream.next() => {
                                let Some(chunk) = next else { return Ok(()) };
                                let chunk = chunk?;
                                link.wire.send(&chunk.data, chunk.timestamp_ms, chunk.keyframe)?;
                            }
                        }
                        tokio::task::yield_now().await;
                    }
                }
            }
        })
    }
    fn send_video_sync(self: Arc<Self>, session: Arc<VideoSession>, frame: VideoFrame) {
        if let Some(link) = self.get(&session)
            && let Err(error) = link
                .wire
                .send(&frame.data, frame.timestamp_ms, frame.keyframe)
        {
            tracing::warn!(%error, "video relay failed");
        }
    }
    fn request_keyframe(&self, session: &VideoSession) {
        if let Some(link) = self.get(session) {
            link.wire.keyframe();
        }
    }
    fn set_video_passthrough(&self, id: &str, enabled: bool) {
        if let Some(link) = lock(&self.0).get(id).and_then(Weak::upgrade) {
            link.wire.passthrough(enabled);
        }
    }
}
