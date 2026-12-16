use std::{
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

pub(crate) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A local, capture-only webcam. Connecting a session does not open the device.
pub struct LocalVideoBackend {
    options: LocalVideoOptions,
    sessions: Mutex<Vec<Arc<Capture>>>,
    closing: tokio::sync::RwLock<()>,
    callbacks: Mutex<Callbacks>,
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
            closing: tokio::sync::RwLock::default(),
            callbacks: Mutex::default(),
            open: Arc::new(device::open),
        })
    }

    fn original(&self, session: &VideoSession) -> Option<Arc<Capture>> {
        lock(&self.sessions)
            .iter()
            .find(|entry| std::ptr::eq(entry.session.as_ref(), session))
            .cloned()
    }

    /// Open the device and start sending RGB frames for this session. Idempotent
    /// while running. Register callbacks before starting capture.
    ///
    /// # Errors
    /// The session is unknown or ended, or the camera could not be opened.
    pub async fn start_capture(&self, session: &VideoSession) -> Result<(), ChannelError> {
        let entry = self
            .original(session)
            .ok_or("camera session is unavailable")?;
        let callbacks = lock(&self.callbacks).clone();
        entry
            .start(self.options, Arc::clone(&self.open), callbacks)
            .await
    }

    /// Release the camera without disconnecting its session.
    ///
    /// # Errors
    /// The capture worker failed to stop.
    pub async fn stop_capture(&self, session: &VideoSession) -> Result<(), ChannelError> {
        self.stop(session, false).await
    }

    async fn stop(&self, session: &VideoSession, end: bool) -> Result<(), ChannelError> {
        if let Some(entry) = self.original(session) {
            entry.stop(end).await?;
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
            let _admission = self
                .closing
                .try_read()
                .map_err(|_| "camera backend is closing")?;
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
            lock(&self.sessions).push(Arc::new(Capture::new(Arc::clone(&session))));
            Ok(session)
        })
    }

    fn disconnect<'a>(&'a self, session: &'a VideoSession) -> VideoFuture<'a> {
        Box::pin(self.stop(session, true))
    }

    fn get_session(&self, id: &str) -> Option<Arc<VideoSession>> {
        lock(&self.sessions)
            .iter()
            .find(|s| s.session.id == id)
            .map(|s| Arc::clone(&s.session))
    }

    fn list_sessions(&self, room: &RoomId) -> Vec<Arc<VideoSession>> {
        lock(&self.sessions)
            .iter()
            .filter(|s| {
                &s.session.room_id == room && *s.session.state.borrow() != VideoSessionState::Ended
            })
            .map(|s| Arc::clone(&s.session))
            .collect()
    }

    fn close(&self) -> VideoFuture<'_> {
        Box::pin(async move {
            let _closing = self.closing.write().await;
            // Preserve the handles across a cancelled close or a driver timeout.
            let sessions = lock(&self.sessions).clone();
            let stops: Vec<_> = sessions.iter().map(|s| s.stop(true)).collect();
            let mut result = Ok(());
            for stop in stops {
                result = result.and(stop.await);
            }
            result?;
            lock(&self.sessions).clear();
            Ok(())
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
