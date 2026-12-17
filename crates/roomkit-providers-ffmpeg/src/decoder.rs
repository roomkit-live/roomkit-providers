use crate::{init, lock, pixels};
use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    video::{VideoDecoderProvider, VideoFrame},
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
};

type Streams = HashMap<String, av::decoder::Video>;

/// Live decoder with a separate keyframe gate for each session and codec.
pub struct FfmpegVideoDecoder {
    output: av::format::Pixel,
    raw_codec: String,
    direct: Mutex<Streams>,
    sessions: Mutex<HashMap<String, Arc<Mutex<Streams>>>>,
}

impl fmt::Debug for FfmpegVideoDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfmpegVideoDecoder")
            .field("raw_codec", &self.raw_codec)
            .finish_non_exhaustive()
    }
}

impl Default for FfmpegVideoDecoder {
    fn default() -> Self {
        Self::with_format(av::format::Pixel::RGB24, "rgb24")
    }
}

impl FfmpegVideoDecoder {
    /// Select the decoded pixel format. The default is RGB24.
    ///
    /// # Errors
    /// The format must be `rgb24`, `bgr24`, `yuv420p` or `nv12`.
    pub fn new(output_format: &str) -> Result<Self, ChannelError> {
        Ok(Self::with_format(
            pixels::pixel(output_format)?,
            output_format,
        ))
    }

    fn with_format(output: av::format::Pixel, name: &str) -> Self {
        Self {
            output,
            raw_codec: format!("raw_{name}"),
            direct: Mutex::default(),
            sessions: Mutex::default(),
        }
    }

    fn receive(&self, streams: &mut Streams, frame: &VideoFrame) -> Option<VideoFrame> {
        if !frame.keyframe && !streams.contains_key(&frame.codec) {
            return None;
        }
        match self.unpack(streams, frame) {
            Ok(picture) => picture,
            Err(error) => {
                streams.remove(&frame.codec);
                tracing::warn!(%error, sequence=frame.sequence, "video decode failed, waiting for keyframe");
                None
            }
        }
    }

    fn unpack(
        &self,
        streams: &mut Streams,
        frame: &VideoFrame,
    ) -> Result<Option<VideoFrame>, ChannelError> {
        use std::collections::hash_map::Entry;
        let decoder = match streams.entry(frame.codec.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(open(&frame.codec)?),
        };
        let packet = packet(frame)?;
        decoder.send_packet(&packet)?;
        let mut picture = av::frame::Video::empty();
        match decoder.receive_frame(&mut picture) {
            Err(av::Error::Other {
                errno: av::error::EAGAIN,
            }) => return Ok(None),
            Err(error) => return Err(error.into()),
            Ok(()) => {}
        }
        let (width, height) = (picture.width(), picture.height());
        let converted = pixels::convert(&picture, self.output, width, height)?;
        let mut output = frame.clone();
        output.data = pixels::pack(&converted)?;
        output.codec.clone_from(&self.raw_codec);
        output.width = width;
        output.height = height;
        output.metadata.insert("decoder".into(), self.name().into());
        Ok(Some(output))
    }
}

fn open(codec: &str) -> Result<av::decoder::Video, ChannelError> {
    init()?;
    let id = match codec {
        "h264" => av::codec::Id::H264,
        "vp8" => av::codec::Id::VP8,
        "vp9" => av::codec::Id::VP9,
        "av1" => av::codec::Id::AV1,
        _ => return Err("unsupported video codec".into()),
    };
    let codec = av::decoder::find(id).ok_or("decoder unavailable in this FFmpeg build")?;
    let mut context = av::codec::Context::new_with_codec(codec);
    // Frame threading can delay the first image by several packets.
    context.set_threading(av::codec::threading::Config::count(1));
    Ok(context.decoder().video()?)
}

// A transport can deliver one bare H.264 NAL, or a whole Annex B access unit.
fn packet(frame: &VideoFrame) -> Result<av::Packet, ChannelError> {
    const PREFIX: &[u8] = &[0, 0, 0, 1];
    let data = &frame.data;
    if data.is_empty() || data.len() > i32::MAX as usize - 128 {
        return Err("invalid packet length".into());
    }
    let prefix =
        if frame.codec == "h264" && !data.starts_with(PREFIX) && !data.starts_with(&[0, 0, 1]) {
            PREFIX
        } else {
            &[]
        };
    let mut packet = av::Packet::new(data.len() + prefix.len());
    let (head, body) = packet
        .data_mut()
        .ok_or("video packet allocation failed")?
        .split_at_mut_checked(prefix.len())
        .ok_or("short video packet")?;
    head.copy_from_slice(prefix);
    body.copy_from_slice(data);
    Ok(packet)
}

impl VideoDecoderProvider for FfmpegVideoDecoder {
    fn name(&self) -> &'static str {
        "FfmpegVideoDecoder"
    }

    fn decode(&self, frame: &VideoFrame) -> Result<Option<VideoFrame>, ChannelError> {
        if frame.is_raw() {
            return Ok(Some(frame.clone()));
        }
        Ok(self.receive(&mut lock(&self.direct), frame))
    }

    fn decode_for_session(
        &self,
        id: &str,
        frame: &VideoFrame,
    ) -> Result<Option<VideoFrame>, ChannelError> {
        if frame.is_raw() {
            return Ok(Some(frame.clone()));
        }
        let streams = Arc::clone(lock(&self.sessions).entry(id.to_owned()).or_default());
        Ok(self.receive(&mut lock(&streams), frame))
    }

    fn reset_session(&self, id: &str) {
        lock(&self.sessions).remove(id);
    }
    fn reset(&self) {
        lock(&self.direct).clear();
        lock(&self.sessions).clear();
    }
    fn close(&self) -> Result<(), ChannelError> {
        self.reset();
        Ok(())
    }
}
