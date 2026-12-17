use crate::{init, lock, pixels};
use bytes::Bytes;
use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    video::{VideoEncoderProvider, VideoFrame},
};
use std::{fmt, sync::Mutex};

/// Encoder settings matching the outbound `PyAV` H.264 provider.
#[derive(Debug, Clone)]
pub struct FfmpegVideoEncoderOptions {
    /// Initial width. The first raw frame sets the actual dimensions.
    pub width: u32,
    /// Initial height. Changes in frame size start a new stream.
    pub height: u32,
    /// Frames per second for presentation timestamps and the keyframe interval.
    pub fps: u32,
    /// Name of the H.264 encoder in the host `FFmpeg` build.
    pub codec: String,
    /// Target bits per second.
    pub bitrate: usize,
    /// Encoder speed preset.
    pub preset: String,
}

impl Default for FfmpegVideoEncoderOptions {
    fn default() -> Self {
        Self {
            width: 512,
            height: 512,
            fps: 30,
            codec: "libx264".into(),
            bitrate: 2_500_000,
            preset: "veryfast".into(),
        }
    }
}

/// One outbound stream. Each returned buffer is one H.264 NAL without a start code.
#[derive(Default)]
pub struct FfmpegVideoEncoder {
    options: FfmpegVideoEncoderOptions,
    stream: Mutex<Option<Stream>>,
}

impl fmt::Debug for FfmpegVideoEncoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfmpegVideoEncoder")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl FfmpegVideoEncoder {
    /// Configure the encoder. Codec allocation is deferred until the first raw frame.
    ///
    /// # Errors
    /// Rejects empty or invalid settings and unavailable H.264 encoders.
    pub fn new(options: FfmpegVideoEncoderOptions) -> Result<Self, ChannelError> {
        if options.width == 0
            || options.height == 0
            || options.fps == 0
            || options.fps > i32::MAX as u32 / 2
            || options.bitrate == 0
            || i64::try_from(options.bitrate).is_err()
            || options.preset.is_empty()
            || options.preset.contains('\0')
        {
            return Err("invalid video encoder settings".into());
        }
        codec(&options.codec)?;
        Ok(Self {
            options,
            stream: Mutex::default(),
        })
    }
}

fn codec(name: &str) -> Result<av::Codec, ChannelError> {
    init()?;
    if name.contains('\0') {
        return Err("invalid encoder name".into());
    }
    av::encoder::find_by_name(name)
        .filter(|codec| codec.id() == av::codec::Id::H264)
        .ok_or_else(|| "H.264 encoder unavailable in this FFmpeg build".into())
}

struct Stream {
    encoder: av::encoder::Video,
    pts: i64,
}

impl Stream {
    fn open(
        settings: &FfmpegVideoEncoderOptions,
        width: u32,
        height: u32,
    ) -> Result<Self, ChannelError> {
        let codec = codec(&settings.codec)?;
        let mut ctx = av::codec::Context::new_with_codec(codec)
            .encoder()
            .video()?;
        ctx.set_width(width);
        ctx.set_height(height);
        ctx.set_format(av::format::Pixel::YUV420P);
        ctx.set_time_base((1, i32::try_from(settings.fps)?));
        ctx.set_bit_rate(settings.bitrate);
        ctx.set_gop(settings.fps * 2);
        ctx.set_max_b_frames(0);
        let mut options = av::Dictionary::new();
        options.set("tune", "zerolatency");
        options.set("preset", &settings.preset);
        options.set("profile", "baseline");
        options.set("level", "3.1");
        options.set("forced-idr", "1");
        Ok(Self {
            encoder: ctx.open_with(options)?,
            pts: 0,
        })
    }

    fn encode(&mut self, mut frame: av::frame::Video) -> Result<Vec<Bytes>, ChannelError> {
        frame.set_pts(Some(self.pts));
        self.encoder.send_frame(&frame)?;
        self.pts += 1;
        self.drain()
    }

    fn drain(&mut self) -> Result<Vec<Bytes>, ChannelError> {
        let mut units = Vec::new();
        drain(&mut self.encoder, |packet| {
            split(packet.data().ok_or("empty encoded packet")?, &mut units)
        })?;
        Ok(units)
    }
}

pub(super) fn drain(
    encoder: &mut av::encoder::Encoder,
    mut consume: impl FnMut(av::Packet) -> Result<(), ChannelError>,
) -> Result<(), ChannelError> {
    loop {
        let mut packet = av::Packet::empty();
        match encoder.receive_packet(&mut packet) {
            Ok(()) => consume(packet)?,
            Err(
                av::Error::Other {
                    errno: av::error::EAGAIN,
                }
                | av::Error::Eof,
            ) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
}

// A four-byte start code contains the three-byte one. Exclude its leading
// zero from the preceding unit, but keep any zeros at the end of the packet.
fn split(packet: &[u8], units: &mut Vec<Bytes>) -> Result<(), ChannelError> {
    let mut start = None;
    let initial = units.len();
    for (index, bytes) in packet.windows(3).enumerate() {
        if bytes != [0, 0, 1] {
            continue;
        }
        if let Some(begin) = start {
            let end = if packet.get(index - 1) == Some(&0) {
                index - 1
            } else {
                index
            };
            if let Some(unit) = packet.get(begin..end).filter(|n| !n.is_empty()) {
                units.push(Bytes::copy_from_slice(unit));
            }
        }
        start = Some(index + 3);
    }
    if let Some(unit) = start
        .and_then(|i| packet.get(i..))
        .filter(|n| !n.is_empty())
    {
        units.push(Bytes::copy_from_slice(unit));
    }
    if initial == units.len() {
        return Err("expected Annex B H.264 output".into());
    }
    Ok(())
}

impl VideoEncoderProvider for FfmpegVideoEncoder {
    fn name(&self) -> &'static str {
        "ffmpeg-h264"
    }

    fn encode(&self, frame: &VideoFrame) -> Result<Vec<Bytes>, ChannelError> {
        if frame.is_encoded() {
            return Ok(vec![frame.data.clone()]);
        }
        init()?;
        let (width, height) = (frame.width, frame.height);
        let input = pixels::unpack(frame)?;
        let image = pixels::convert(&input, av::format::Pixel::YUV420P, width, height)?;
        let mut state = lock(&self.stream);
        let stream = match state.as_mut() {
            Some(stream)
                if stream.encoder.width() == width && stream.encoder.height() == height =>
            {
                stream
            }
            _ => state.insert(Stream::open(&self.options, width, height)?),
        };
        let result = stream.encode(image);
        if result.is_err() {
            *state = None;
        }
        result
    }

    fn flush(&self) -> Result<Vec<Bytes>, ChannelError> {
        let Some(mut stream) = lock(&self.stream).take() else {
            return Ok(Vec::new());
        };
        stream.encoder.send_eof()?;
        stream.drain()
    }
    fn reset(&self) {
        *lock(&self.stream) = None;
    }
    fn close(&self) -> Result<(), ChannelError> {
        self.reset();
        Ok(())
    }
}
