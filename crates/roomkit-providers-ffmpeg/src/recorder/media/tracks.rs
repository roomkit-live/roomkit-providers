//! Track declarations outlive their encoders so the result includes speakers who left.
use super::{
    audio::Audio,
    video::{self, Video},
};
use ffmpeg_next::format::context::Output;
use roomkit::{
    ChannelError,
    recorder::{MediaRecordingConfig, RecordingTrack},
};

enum Encoder {
    Voice(Audio),
    Picture(Video),
}

pub(super) struct Track {
    pub(super) desc: RecordingTrack,
    pub(super) pending: Vec<(Vec<u8>, Option<f64>)>,
    pub(super) ended: bool,
    pub(super) written: bool,
    encoder: Option<Encoder>,
}

impl Track {
    pub(super) fn new(desc: RecordingTrack) -> Self {
        Self {
            desc,
            pending: Vec::new(),
            ended: false,
            written: false,
            encoder: None,
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.desc.kind == "audio"
            || (self.desc.width.is_some() && self.desc.height.is_some())
            || (!video::encoded(&self.desc.codec)
                && (!self.desc.codec.is_empty() || !self.pending.is_empty()))
    }
    pub(super) fn queue(
        &mut self,
        desc: &RecordingTrack,
        data: &[u8],
        stamp: Option<f64>,
    ) -> Result<(), ChannelError> {
        // The session tap fills the initially empty declaration on the first image.
        if self.desc.codec.is_empty() {
            self.desc.codec.clone_from(&desc.codec);
        }
        self.desc.width = self.desc.width.or(desc.width);
        self.desc.height = self.desc.height.or(desc.height);
        self.pending.push((data.to_vec(), stamp));
        if !self.ready()
            && video::encoded(&self.desc.codec)
            && let Some((width, height)) = video::dimensions(
                &self.desc.codec,
                self.pending.iter().map(|(p, _)| p.as_slice()),
            )?
        {
            self.desc.width = Some(width);
            self.desc.height = Some(height);
        }
        Ok(())
    }
    pub(super) fn add(
        &mut self,
        output: &mut Output,
        config: &MediaRecordingConfig,
    ) -> Result<(), ChannelError> {
        self.encoder = Some(if self.desc.kind == "audio" {
            Encoder::Voice(Audio::add(output, config, &self.desc)?)
        } else {
            Encoder::Picture(Video::add(output, config, &self.desc)?)
        });
        Ok(())
    }
    pub(super) fn push(
        &mut self,
        output: &mut Output,
        data: &[u8],
        elapsed: Option<f64>,
    ) -> Result<(), ChannelError> {
        match &mut self.encoder {
            Some(Encoder::Voice(audio)) => audio.push(output, data, elapsed),
            Some(Encoder::Picture(video)) => video.push(output, data, elapsed),
            None => Ok(()),
        }
    }
    pub(super) fn replay(
        &mut self,
        output: &mut Output,
        origin: Option<f64>,
    ) -> Result<(), ChannelError> {
        for (data, stamp) in std::mem::take(&mut self.pending) {
            let elapsed = stamp.zip(origin).map(|(s, o)| s - o);
            if self.desc.kind == "audio" && elapsed.is_some_and(|ms| ms < 0.0) {
                continue;
            }
            if let Err(error) = self.push(output, &data, elapsed) {
                tracing::warn!(%error,"skipping invalid buffered recording frame");
            }
        }
        if self.ended {
            self.flush(output)?;
        }
        Ok(())
    }
    pub(super) fn flush(&mut self, output: &mut Output) -> Result<(), ChannelError> {
        match self.encoder.take() {
            Some(Encoder::Voice(mut audio)) => {
                let result = audio.flush(output);
                self.written = audio.packets.written;
                result
            }
            Some(Encoder::Picture(mut video)) => {
                let result = video.flush(output);
                self.written = video.track.packets.written;
                result
            }
            None => Ok(()),
        }
    }
}
