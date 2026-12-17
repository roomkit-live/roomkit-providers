//! Multiplex room feeds with a single capture clock per handle.
mod audio;
mod tracks;
mod video;
use super::{muxer, storage};
use crate::{init, lock};
use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    model::Timestamp,
    recorder::{
        MediaRecorder, MediaRecordingConfig, MediaRecordingHandle, MediaRecordingResult,
        RecordingTrack,
    },
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::Instant,
};
use tracks::Track;

fn ticks(elapsed: Option<f64>, rate: u32) -> Result<Option<i64>, ChannelError> {
    let Some(ms) = elapsed else {
        return Ok(None);
    };
    let units = (ms / 1000.0 * f64::from(rate)).round_ties_even();
    if !units.is_finite() || units >= 9.0e15 {
        return Err("invalid recording timestamp".into());
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "finite, rounded and within the integer range"
    )]
    let pts = units.max(0.0) as i64;
    Ok(Some(pts))
}

struct Recording {
    config: MediaRecordingConfig,
    path: String,
    started: Instant,
    origin: Option<f64>,
    tracks: Vec<Track>,
    output: Option<av::format::context::Output>,
    reserved: bool,
}

impl Recording {
    fn add(&mut self, desc: &RecordingTrack) -> Result<(), ChannelError> {
        if self.output.is_some() {
            tracing::warn!(track=%desc.id, "late track cannot be recorded after the container header");
            return Ok(());
        }
        if !matches!(desc.kind.as_str(), "audio" | "video" | "screen_share") {
            return Err("unsupported recording track".into());
        }
        self.tracks.push(Track::new(desc.clone()));
        Ok(())
    }

    fn remove(&mut self, desc: &RecordingTrack) -> Result<(), ChannelError> {
        let Some(t) = self
            .tracks
            .iter_mut()
            .find(|t| t.desc.id == desc.id && !t.ended)
        else {
            return Ok(());
        };
        t.ended = true;
        if let Some(output) = &mut self.output {
            t.flush(output)?;
        } else if t.pending.is_empty() {
            self.tracks.retain(|t| t.desc.id != desc.id);
            self.start_if_ready(false)?;
        }
        Ok(())
    }

    fn push(
        &mut self,
        desc: &RecordingTrack,
        data: &[u8],
        stamp: Option<f64>,
    ) -> Result<(), ChannelError> {
        if data.is_empty() {
            return Ok(());
        }
        if stamp.is_some_and(|ms| !ms.is_finite()) {
            return Err("invalid recording timestamp".into());
        }
        let Some(t) = self
            .tracks
            .iter_mut()
            .find(|t| t.desc.id == desc.id && !t.ended)
        else {
            return Ok(());
        };
        if let Some(output) = &mut self.output {
            let elapsed = stamp.map(|ms| ms - *self.origin.get_or_insert(ms));
            return t.push(output, data, elapsed);
        }
        if self.reserved {
            return Err("room recording header failed".into());
        }
        t.queue(desc, data, stamp)?;
        self.start_if_ready(false)
    }

    fn start_if_ready(&mut self, closing: bool) -> Result<(), ChannelError> {
        if self.reserved || !self.tracks.iter().any(|t| !t.pending.is_empty()) {
            return Ok(());
        }
        if closing {
            self.tracks.retain(|t| !t.pending.is_empty() && t.ready());
            if self.tracks.is_empty() {
                return Ok(());
            }
        } else if !self.tracks.iter().all(Track::ready) {
            return Ok(());
        }
        // Camera setup can lag behind audio. Match PyAV's common start and
        // remove microphone pre-roll captured before the last source was ready.
        self.origin = self
            .tracks
            .iter()
            .filter_map(|t| t.pending.iter().find_map(|(_, ms)| *ms))
            .reduce(f64::max);
        muxer::reserve(&self.path)?;
        self.reserved = true;
        let mut output = av::format::output(&self.path)?;
        for track in &mut self.tracks {
            track.add(&mut output, &self.config)?;
        }
        let mut options = av::Dictionary::new();
        options.set("max_interleave_delta", "0");
        output.write_header_with(options)?;
        self.output = Some(output);
        if let Some(writer) = &mut self.output {
            for track in &mut self.tracks {
                track.replay(writer, self.origin)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, id: String) -> Result<MediaRecordingResult, ChannelError> {
        let mut result = self.start_if_ready(true);
        if let Some(mut output) = self.output.take() {
            for track in &mut self.tracks {
                result = result.and(track.flush(&mut output));
            }
            result = result.and(output.write_trailer().map_err(Into::into));
        }
        // Even a failed trailer or header can leave bytes on disk.
        let (url, size_bytes) = if self.reserved {
            storage::protect(&self.path, self.config.encryption.as_deref())?
        } else if std::path::Path::new(&self.path).try_exists()? {
            (String::new(), 0)
        } else {
            (self.path, 0)
        };
        result?;
        Ok(MediaRecordingResult {
            id,
            url,
            size_bytes,
            format: self.config.format,
            duration_seconds: self.started.elapsed().as_secs_f64(),
            tracks: self
                .tracks
                .into_iter()
                .filter(|t| t.written)
                .map(|t| t.desc)
                .collect(),
        })
    }
}

type Slot = Arc<Mutex<Option<Recording>>>;

/// Record a room's audio, cameras and shared screens in one local file (§12.11).
/// Declare every track before the first write. Storage must be encrypted at rest
/// or the application must supply a recording cipher.
#[derive(Default)]
pub struct FfmpegMediaRecorder {
    active: Mutex<HashMap<String, Slot>>,
}
impl fmt::Debug for FfmpegMediaRecorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfmpegMediaRecorder")
            .finish_non_exhaustive()
    }
}
impl FfmpegMediaRecorder {
    /// Create an empty recorder. Configure each recording on its binding.
    pub fn new() -> Self {
        Self::default()
    }
    fn with(
        &self,
        handle: &MediaRecordingHandle,
        apply: impl FnOnce(&mut Recording) -> Result<(), ChannelError>,
    ) -> Result<(), ChannelError> {
        let slot = lock(&self.active).get(&handle.id).cloned();
        if let Some(slot) = slot
            && let Some(r) = lock(&slot).as_mut()
        {
            apply(r)?;
        }
        Ok(())
    }
}
impl MediaRecorder for FfmpegMediaRecorder {
    fn name(&self) -> &'static str {
        "ffmpeg"
    }
    fn on_recording_start(
        &self,
        config: &MediaRecordingConfig,
    ) -> Result<MediaRecordingHandle, ChannelError> {
        if !config.storage_encrypted_at_rest && config.encryption.is_none() {
            return Err("room recording requires encryption or storage_encrypted_at_rest".into());
        }
        // The application cipher receives exactly one path.
        if !matches!(
            config.format.to_ascii_lowercase().as_str(),
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "wav" | "m4a" | "ogg" | "flac" | "mp3"
        ) {
            return Err("room recordings require a single-file format".into());
        }
        init()?;
        let mut id = uuid::Uuid::new_v4().simple().to_string();
        id.truncate(12);
        let now = jiff::Timestamp::now();
        let stamp = now.strftime("%Y%m%dT%H%M%S");
        let path = storage::resolve(
            &config.storage,
            &format!("room_{id}_{stamp}.{}", config.format),
        )?;
        let mut handle = MediaRecordingHandle::new(id.clone(), String::new());
        handle.started_at = Some(Timestamp::from_unix_millis(now.as_millisecond())?);
        handle.path.clone_from(&path);
        let recording = Recording {
            config: config.clone(),
            path,
            started: Instant::now(),
            origin: None,
            tracks: Vec::new(),
            output: None,
            reserved: false,
        };
        lock(&self.active).insert(id, Arc::new(Mutex::new(Some(recording))));
        Ok(handle)
    }
    fn on_recording_stop(
        &self,
        handle: &MediaRecordingHandle,
    ) -> Result<MediaRecordingResult, ChannelError> {
        let slot = lock(&self.active).remove(&handle.id);
        match slot.and_then(|s| lock(&s).take()) {
            Some(r) => r.finish(handle.id.clone()),
            None => Ok(MediaRecordingResult::new(handle.id.clone())),
        }
    }
    fn on_track_added(
        &self,
        handle: &MediaRecordingHandle,
        track: &RecordingTrack,
    ) -> Result<(), ChannelError> {
        self.with(handle, |r| r.add(track))
    }
    fn on_track_removed(
        &self,
        handle: &MediaRecordingHandle,
        track: &RecordingTrack,
    ) -> Result<(), ChannelError> {
        self.with(handle, |r| r.remove(track))
    }
    fn on_data(
        &self,
        handle: &MediaRecordingHandle,
        track: &RecordingTrack,
        data: &[u8],
        timestamp_ms: Option<f64>,
    ) -> Result<(), ChannelError> {
        self.with(handle, |r| r.push(track, data, timestamp_ms))
    }
    fn close(&self) {
        let active = std::mem::take(&mut *lock(&self.active));
        for (id, slot) in active {
            let recording = lock(&slot).take();
            if let Some(recording) = recording
                && let Err(error) = recording.finish(id)
            {
                tracing::error!(%error,"failed to close room recording");
            }
        }
    }
}
impl Drop for FfmpegMediaRecorder {
    fn drop(&mut self) {
        self.close();
    }
}
