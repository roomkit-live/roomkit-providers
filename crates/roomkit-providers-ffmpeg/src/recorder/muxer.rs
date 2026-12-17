//! Shared packet writing and video encoding for session and room recordings.
use crate::{encoder::drain, pixels};
use av::format::context::Output;
use ffmpeg_next as av;
use roomkit::{ChannelError, video::VideoRecordingConfig};
use std::fs::{self, OpenOptions};

pub(super) struct Settings {
    fps: i32,
    codec: av::Codec,
    auto_nvenc: bool,
}

fn find(name: &str) -> Result<av::Codec, ChannelError> {
    if name.contains('\0') {
        return Err("invalid video codec name".into());
    }
    av::encoder::find_by_name(name)
        .filter(av::Codec::is_video)
        .ok_or_else(|| "video encoder unavailable in this FFmpeg build".into())
}

impl Settings {
    pub(super) fn new(config: &VideoRecordingConfig) -> Result<Self, ChannelError> {
        // PyAV passes the integer part of the configured rate to add_stream.
        if !(1.0..=f64::from(i32::MAX)).contains(&config.fps) {
            return Err("invalid video frame rate".into());
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "validated integer rate as in PyAV"
        )]
        let fps = config.fps as i32;
        let (codec, auto_nvenc) = if config.codec == "auto" {
            match find("h264_nvenc") {
                Ok(codec) => (codec, true),
                Err(_) => (find("libx264")?, false),
            }
        } else {
            (find(&config.codec)?, false)
        };
        Ok(Self {
            fps,
            codec,
            auto_nvenc,
        })
    }

    pub(super) fn room(codec: &str, fps: u32) -> Result<Self, ChannelError> {
        if fps == 0 {
            return Err("invalid video frame rate".into());
        }
        let codec = find(codec).or_else(|_| {
            tracing::warn!("room video encoder unavailable, using libx264");
            find("libx264")
        })?;
        Ok(Self {
            fps: i32::try_from(fps)?,
            codec,
            auto_nvenc: false,
        })
    }

    fn encoder(
        &self,
        output: &Output,
        width: u32,
        height: u32,
        live: bool,
    ) -> Result<av::encoder::Video, ChannelError> {
        let open = |codec| {
            let mut ctx = av::codec::Context::new_with_codec(codec)
                .encoder()
                .video()?;
            ctx.set_width(width);
            ctx.set_height(height);
            ctx.set_format(av::format::Pixel::YUV420P);
            ctx.set_time_base((1, self.fps));
            ctx.set_frame_rate(Some((self.fps, 1)));
            if output
                .format()
                .flags()
                .contains(av::format::Flags::GLOBAL_HEADER)
            {
                ctx.set_flags(av::codec::Flags::GLOBAL_HEADER);
            }
            if live && codec.name() == "libx264" {
                let mut opts = av::Dictionary::new();
                opts.set("tune", "zerolatency");
                opts.set("preset", "ultrafast");
                ctx.open_with(opts)
            } else {
                ctx.open()
            }
        };
        // A build can list NVENC even when the machine has no usable GPU.
        match open(self.codec) {
            Err(_) if self.auto_nvenc => {
                tracing::warn!("NVENC could not start, using libx264 for this recording");
                Ok(open(find("libx264")?)?)
            }
            result => Ok(result?),
        }
    }
}

pub(super) fn reserve(path: &str) -> Result<(), ChannelError> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Never let FFmpeg truncate an existing recording.
    let _file = options.write(true).create_new(true).open(path)?;
    Ok(())
}

pub(super) struct Packets {
    index: usize,
    pub(super) written: bool,
}
impl Packets {
    pub(super) fn new(index: usize) -> Self {
        Self {
            index,
            written: false,
        }
    }
    pub(super) fn drain(
        &mut self,
        encoder: &mut av::encoder::Encoder,
        output: &mut Output,
    ) -> Result<(), ChannelError> {
        let clock = encoder.time_base();
        // MP4 selects its own track timescales when it writes the header.
        let time_base = output
            .stream(self.index)
            .ok_or("missing stream")?
            .time_base();
        drain(encoder, |mut packet| {
            packet.set_stream(self.index);
            if packet.duration() == 0 {
                packet.set_duration(1);
            }
            packet.rescale_ts(clock, time_base);
            packet.write_interleaved(output)?;
            self.written = true;
            Ok(())
        })
    }
}

pub(super) struct VideoTrack {
    encoder: av::encoder::Video,
    pub(super) packets: Packets,
}

impl VideoTrack {
    pub(super) fn add(
        output: &mut Output,
        settings: &Settings,
        width: u32,
        height: u32,
        live: bool,
    ) -> Result<Self, ChannelError> {
        if width < 2 || height < 2 || u64::from(width) * u64::from(height) > i32::MAX as u64 / 3 {
            return Err("invalid video dimensions".into());
        }
        let encoder = settings.encoder(output, width, height, live)?;
        let mut stream = output.add_stream(encoder.codec())?;
        stream.set_time_base(encoder.time_base());
        stream.set_rate((settings.fps, 1));
        stream.set_avg_frame_rate((settings.fps, 1));
        stream.set_parameters(&encoder);
        Ok(Self {
            encoder,
            packets: Packets::new(stream.index()),
        })
    }
    pub(super) fn push(
        &mut self,
        output: &mut Output,
        input: &av::frame::Video,
        pts: i64,
    ) -> Result<(), ChannelError> {
        let mut frame = pixels::convert(
            input,
            av::format::Pixel::YUV420P,
            self.encoder.width(),
            self.encoder.height(),
        )?;
        frame.set_pts(Some(pts));
        self.encoder.send_frame(&frame)?;
        self.packets.drain(&mut self.encoder, output)
    }
    pub(super) fn flush(&mut self, output: &mut Output) -> Result<(), ChannelError> {
        self.encoder.send_eof()?;
        self.packets.drain(&mut self.encoder, output)
    }
}

pub(super) struct Muxer {
    video: VideoTrack,
    output: Output,
}
impl Muxer {
    pub(super) fn open(
        path: &str,
        settings: &Settings,
        width: u32,
        height: u32,
    ) -> Result<Self, ChannelError> {
        reserve(path)?;
        let result = Self::write_header(path, settings, width, height);
        if result.is_err() {
            fs::remove_file(path)?;
        }
        result
    }

    fn write_header(
        path: &str,
        settings: &Settings,
        width: u32,
        height: u32,
    ) -> Result<Self, ChannelError> {
        let mut output = av::format::output(path)?;
        let video = VideoTrack::add(&mut output, settings, width, height, false)?;
        output.write_header()?;
        Ok(Self { video, output })
    }
    pub(super) fn push(&mut self, input: &av::frame::Video, pts: i64) -> Result<(), ChannelError> {
        self.video.push(&mut self.output, input, pts)
    }
    pub(super) fn finish(mut self) -> Result<(), ChannelError> {
        let drained = self.video.flush(&mut self.output);
        drained.and(self.output.write_trailer().map_err(Into::into))
    }
}
