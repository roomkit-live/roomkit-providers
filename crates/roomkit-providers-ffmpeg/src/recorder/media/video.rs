//! Encoded access units and tightly packed raw camera or screen frames.
use super::{
    super::muxer::{Settings, VideoTrack},
    ticks,
};
use crate::{decoder, pixels};
use av::format::context::Output;
use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    recorder::{MediaRecordingConfig, RecordingTrack},
};

pub(super) fn encoded(codec: &str) -> bool {
    matches!(codec, "h264" | "vp8" | "vp9" | "av1")
}

pub(super) fn dimensions<'a>(
    codec: &str,
    packets: impl Iterator<Item = &'a [u8]>,
) -> Result<Option<(u32, u32)>, ChannelError> {
    let mut probe = decoder::open(codec)?;
    let mut image = av::frame::Video::empty();
    for data in packets {
        let packet = decoder::packet(codec, data)?;
        if probe.send_packet(&packet).is_ok() && probe.receive_frame(&mut image).is_ok() {
            return Ok(Some((image.width(), image.height())));
        }
    }
    probe.send_eof()?;
    Ok(probe
        .receive_frame(&mut image)
        .is_ok()
        .then(|| (image.width(), image.height())))
}

pub(super) struct Video {
    pub(super) track: VideoTrack,
    decoder: Option<av::decoder::Video>,
    last_pts: i64,
    fps: u32,
    width: u32,
    height: u32,
    codec: String,
}
impl Video {
    pub(super) fn add(
        output: &mut Output,
        config: &MediaRecordingConfig,
        desc: &RecordingTrack,
    ) -> Result<Self, ChannelError> {
        let width = desc.width.unwrap_or(640);
        let height = desc.height.unwrap_or(480);
        let fps = config.video_fps;
        let settings = Settings::room(&config.video_codec, fps)?;
        let codec = if desc.codec.is_empty() {
            "raw_rgb24".to_owned()
        } else {
            desc.codec.clone()
        };
        let decoder = encoded(&codec).then(|| decoder::open(&codec)).transpose()?;
        let track = VideoTrack::add(output, &settings, width & !1, height & !1, true)?;
        Ok(Self {
            track,
            decoder,
            last_pts: -1,
            fps,
            width,
            height,
            codec,
        })
    }
    pub(super) fn push(
        &mut self,
        output: &mut Output,
        data: &[u8],
        elapsed: Option<f64>,
    ) -> Result<(), ChannelError> {
        if let Some(decoder) = &mut self.decoder {
            decoder.send_packet(&decoder::packet(&self.codec, data)?)?;
            return self.receive(output, elapsed);
        }
        let (mut w, mut h) = (self.width, self.height);
        if matches!(self.codec.as_str(), "raw_rgb24" | "raw_bgr24")
            && data.len() as u64 == u64::from(w & !1) * u64::from(h & !1) * 3
        {
            w &= !1;
            h &= !1;
        }
        let image = pixels::unpack_bytes(&self.codec, w, h, data)?;
        self.write(output, &image, elapsed)
    }

    fn receive(&mut self, output: &mut Output, elapsed: Option<f64>) -> Result<(), ChannelError> {
        while let Some(decoder) = &mut self.decoder {
            let mut image = av::frame::Video::empty();
            match decoder.receive_frame(&mut image) {
                Err(
                    av::Error::Other {
                        errno: av::error::EAGAIN,
                    }
                    | av::Error::Eof,
                ) => break,
                Err(e) => return Err(e.into()),
                Ok(()) => self.write(output, &image, elapsed)?,
            }
        }
        Ok(())
    }

    fn write(
        &mut self,
        output: &mut Output,
        image: &av::frame::Video,
        elapsed: Option<f64>,
    ) -> Result<(), ChannelError> {
        let pts = ticks(elapsed, self.fps)?
            .unwrap_or(0)
            .max(self.last_pts + 1);
        self.track.push(output, image, pts)?;
        self.last_pts = pts;
        Ok(())
    }

    pub(super) fn flush(&mut self, output: &mut Output) -> Result<(), ChannelError> {
        let decoded = if let Some(decoder) = &mut self.decoder {
            decoder
                .send_eof()
                .map_err(ChannelError::from)
                .and_then(|()| self.receive(output, None))
        } else {
            Ok(())
        };
        decoded.and(self.track.flush(output))
    }
}
