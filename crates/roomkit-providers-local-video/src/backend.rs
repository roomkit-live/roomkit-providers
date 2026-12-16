use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use roomkit::{
    ChannelError,
    model::{ChannelId, Metadata, ParticipantId, RoomId},
    video::{
        VideoBackend, VideoDisconnectCallback, VideoFuture, VideoOutput, VideoReceivedCallback,
        VideoSession, VideoSessionOptions, VideoSessionReadyCallback, VideoSessionState,
    },
};
use uuid::Uuid;

use crate::{
    LocalVideoOptions,
    capture::{Callbacks, Capture},
    device::{self, Open},
};

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A local, capture-only webcam. Connecting a session does not open the device.
pub struct LocalVideoBackend {
    options: LocalVideoOptions,
    sessions: Mutex<Vec<Arc<VideoSession>>>,
    callbacks: Mutex<Callbacks>,
    // Serialize device transitions, never frame delivery or session lookups.
    captures: tokio::sync::Mutex<HashMap<String, Capture>>,
    pub(crate) open: Open,
}

impl fmt::Debug for LocalVideoBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalVideoBackend")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl LocalVideoBackend {
    /// Configure a camera without acquiring it.
    ///
    /// # Errors
    /// A frame dimension or the requested frame rate is zero.
    pub fn new(options: LocalVideoOptions) -> Result<Self, ChannelError> {
        if options.width == 0 || options.height == 0 || options.fps == 0 {
            return Err("camera width, height and fps must be positive".into());
        }
        Ok(Self {
            options,
            sessions: Mutex::default(),
            callbacks: Mutex::default(),
            captures: tokio::sync::Mutex::default(),
            open: Arc::new(device::open),
        })
    }

    fn original(&self, session: &VideoSession) -> Option<Arc<VideoSession>> {
        self.get_session(&session.id)
            .filter(|known| std::ptr::eq(known.as_ref(), session))
    }

    /// Open the device and start sending RGB frames for this session. Idempotent
    /// while running. Register callbacks before starting capture.
    ///
    /// # Errors
    /// The session is unknown or ended, or the camera could not be opened.
    pub async fn start_capture(&self, session: &VideoSession) -> Result<(), ChannelError> {
        let mut captures = self.captures.lock().await;
        let session = self
            .original(session)
            .filter(|known| *known.state.borrow() != VideoSessionState::Ended)
            .ok_or("camera session is unavailable")?;
        if let Some(previous) = captures.get_mut(&session.id) {
            if previous.running() {
                return Ok(());
            }
            // A cancelled stop may still be releasing the native device.
            previous.stop().await?;
            captures.remove(&session.id);
        }
        let callbacks = lock(&self.callbacks).clone();
        let capture = Capture::start(
            self.options,
            Arc::clone(&self.open),
            Arc::clone(&session),
            callbacks,
        )
        .await?;
        captures.insert(session.id.clone(), capture);
        Ok(())
    }

    /// Release the camera without disconnecting its session.
    ///
    /// # Errors
    /// The capture worker failed to stop.
    pub async fn stop_capture(&self, session: &VideoSession) -> Result<(), ChannelError> {
        self.stop(session, false).await
    }

    async fn stop(&self, session: &VideoSession, end: bool) -> Result<(), ChannelError> {
        let mut captures = self.captures.lock().await;
        if self.original(session).is_none() {
            return Ok(());
        }
        if let Some(capture) = captures.get_mut(&session.id) {
            capture.stop().await?;
            captures.remove(&session.id);
        }
        if end {
            session.state.send_replace(VideoSessionState::Ended);
        }
        Ok(())
    }
}

impl VideoBackend for LocalVideoBackend {
    fn name(&self) -> &'static str {
        "LocalVideoBackend"
    }

    fn connect<'a>(
        &'a self,
        room: &'a RoomId,
        participant: &'a ParticipantId,
        channel: &'a ChannelId,
        metadata: Option<Metadata>,
    ) -> VideoFuture<'a, Arc<VideoSession>> {
        Box::pin(async move {
            let mut attributes = Metadata::new();
            attributes.insert("device".into(), self.options.device.into());
            attributes.insert("width".into(), self.options.width.into());
            attributes.insert("height".into(), self.options.height.into());
            attributes.insert("fps".into(), self.options.fps.into());
            attributes.insert("backend".into(), self.name().into());
            if let Some(metadata) = metadata {
                attributes.extend(metadata);
            }
            let session = Arc::new(VideoSession::new(
                Uuid::new_v4().simple().to_string(),
                room.clone(),
                participant.clone(),
                channel.clone(),
                VideoSessionOptions {
                    state: VideoSessionState::Active,
                    metadata: attributes,
                    ..Default::default()
                },
            ));
            lock(&self.sessions).push(Arc::clone(&session));
            Ok(session)
        })
    }

    fn disconnect<'a>(&'a self, session: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(self.stop(session, true))
    }

    fn get_session(&self, id: &str) -> Option<Arc<VideoSession>> {
        lock(&self.sessions).iter().find(|s| s.id == id).cloned()
    }

    fn list_sessions(&self, room: &RoomId) -> Vec<Arc<VideoSession>> {
        lock(&self.sessions)
            .iter()
            .filter(|s| &s.room_id == room)
            .cloned()
            .collect()
    }

    fn close(&self) -> VideoFuture<'_> {
        Box::pin(async move {
            let mut captures = self.captures.lock().await;
            for capture in captures.values_mut() {
                capture.cancel();
            }
            let mut result = Ok(());
            for capture in captures.values_mut() {
                result = result.and(capture.stop().await);
            }
            captures.clear();
            for session in lock(&self.sessions).drain(..) {
                session.state.send_replace(VideoSessionState::Ended);
            }
            result
        })
    }

    // Like the Python webcam backend, the transport has no outbound display.
    fn send_video<'a>(&'a self, _: &'a VideoSession, _: VideoOutput) -> VideoFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    fn on_video_received(&self, callback: VideoReceivedCallback) {
        lock(&self.callbacks).frames.push(callback);
    }

    fn on_session_ready(&self, callback: VideoSessionReadyCallback) {
        lock(&self.callbacks).ready.push(callback);
    }

    fn on_client_disconnected(&self, callback: VideoDisconnectCallback) {
        lock(&self.callbacks).disconnected.push(callback);
    }
}
