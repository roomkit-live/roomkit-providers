//! Session recording. The video channel owns the start, tap and stop calls.
mod media;
mod muxer;
mod storage;
pub use media::FfmpegMediaRecorder;

use crate::{init, lock, pixels};
use muxer::{Muxer, Settings};
use roomkit::{
    ChannelError,
    video::{
        VideoFrame, VideoRecorder, VideoRecordingConfig, VideoRecordingHandle,
        VideoRecordingResult, VideoSession,
    },
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::Instant,
};
use uuid::Uuid;

struct Recording {
    config: VideoRecordingConfig,
    settings: Settings,
    result: VideoRecordingResult,
    started: Instant,
    writer: Option<Muxer>,
}

impl Recording {
    fn push(&mut self, frame: &VideoFrame) -> Result<(), ChannelError> {
        let input = pixels::unpack(frame)?;
        let writer = match &mut self.writer {
            Some(writer) => writer,
            slot @ None => slot.insert(Muxer::open(
                &self.result.url,
                &self.settings,
                frame.width,
                frame.height,
            )?),
        };
        writer.push(&input, i64::try_from(self.result.frame_count)?)?;
        self.result.frame_count += 1;
        Ok(())
    }

    fn finish(mut self) -> Result<VideoRecordingResult, ChannelError> {
        self.result.duration_seconds = (self.started.elapsed().as_secs_f64() * 100.).round() / 100.;
        if let Some(writer) = self.writer.take() {
            // The output must be closed before encryption. Even a failed flush
            // can leave a partial file that needs the same protection.
            let flushed = writer.finish();
            storage::store(&self.config, &mut self.result)?;
            flushed?;
        } else if std::path::Path::new(&self.result.url).try_exists()? {
            // A failed exclusive open must not hand back somebody else's file.
            self.result.url.clear();
        }
        Ok(self.result)
    }
}

// A callback that raced stop may still hold a slot. Taking its recording
// first ensures a late tap cannot reopen the file during encryption.
type Slot = Arc<Mutex<Option<Recording>>>;

/// Record the processed video of each session to a separate file.
/// Configure the destination, codec, frame rate and cipher in
/// [`VideoRecordingConfig`]. The first raw frame sets the track dimensions.
#[derive(Default)]
pub struct FfmpegVideoRecorder {
    active: Mutex<HashMap<String, Slot>>,
}

impl fmt::Debug for FfmpegVideoRecorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfmpegVideoRecorder")
            .finish_non_exhaustive()
    }
}

impl FfmpegVideoRecorder {
    /// Create a recorder. Each session supplies its own configuration.
    pub fn new() -> Self {
        Self::default()
    }
}

impl VideoRecorder for FfmpegVideoRecorder {
    fn name(&self) -> &'static str {
        "FfmpegVideoRecorder"
    }

    fn start(
        &self,
        session: &VideoSession,
        config: &VideoRecordingConfig,
    ) -> Result<VideoRecordingHandle, ChannelError> {
        init()?;
        let settings = Settings::new(config)?;
        let mut id = Uuid::new_v4().simple().to_string();
        id.truncate(12);
        let mut handle = VideoRecordingHandle::new(id.clone(), session.id.clone());
        let mut result = VideoRecordingResult::new(id.clone());
        (handle.path, result.format) = storage::destination(&session.id, &id, config)?;
        result.url.clone_from(&handle.path);
        let recording = Recording {
            config: config.clone(),
            settings,
            result,
            started: Instant::now(),
            writer: None,
        };
        lock(&self.active).insert(id, Arc::new(Mutex::new(Some(recording))));
        Ok(handle)
    }

    fn tap_frame(
        &self,
        handle: &VideoRecordingHandle,
        frame: &VideoFrame,
    ) -> Result<(), ChannelError> {
        if !frame.is_raw() {
            return Ok(());
        }
        let slot = lock(&self.active).get(&handle.id).cloned();
        if let Some(slot) = slot
            && let Some(recording) = lock(&slot).as_mut()
        {
            recording.push(frame)?;
        }
        Ok(())
    }

    fn stop(&self, handle: &VideoRecordingHandle) -> Result<VideoRecordingResult, ChannelError> {
        let slot = lock(&self.active).remove(&handle.id);
        match slot.and_then(|slot| lock(&slot).take()) {
            Some(recording) => recording.finish(),
            None => Ok(VideoRecordingResult::new(handle.id.clone())),
        }
    }

    fn close(&self) -> Result<(), ChannelError> {
        let recordings = std::mem::take(&mut *lock(&self.active));
        for slot in recordings.into_values() {
            let recording = lock(&slot).take();
            if let Some(recording) = recording
                && let Err(error) = recording.finish()
            {
                tracing::error!(%error, "video recording failed to close");
            }
        }
        Ok(())
    }
}

impl Drop for FfmpegVideoRecorder {
    fn drop(&mut self) {
        drop(self.close());
    }
}
