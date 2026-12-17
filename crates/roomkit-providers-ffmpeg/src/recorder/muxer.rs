//! One file has a single video track, with a fixed size and frame rate.
use crate::{encoder::drain, pixels};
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

    fn encoder(
        &self,
        output: &av::format::context::Output,
        width: u32,
        height: u32,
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
            ctx.open()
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

pub(super) struct Muxer {
    encoder: av::encoder::Video,
    output: av::format::context::Output,
    time_base: av::Rational,
}

impl Muxer {
    pub(super) fn open(
        path: &str,
        settings: &Settings,
        width: u32,
        height: u32,
    ) -> Result<Self, ChannelError> {
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        // Never let FFmpeg truncate an existing recording.
        let _file = options.write(true).create_new(true).open(path)?;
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
        let encoder = settings.encoder(&output, width, height)?;
        let mut stream = output.add_stream(encoder.codec())?;
        stream.set_time_base(encoder.time_base());
        stream.set_rate((settings.fps, 1));
        stream.set_avg_frame_rate((settings.fps, 1));
        stream.set_parameters(&encoder);
        output.write_header()?;
        // MP4 selects its own track timescale when it writes the header.
        let time_base = output.stream(0).ok_or("missing video track")?.time_base();
        Ok(Self {
            encoder,
            output,
            time_base,
        })
    }

    pub(super) fn push(&mut self, input: &av::frame::Video, pts: i64) -> Result<(), ChannelError> {
        let mut frame = pixels::convert(
            input,
            av::format::Pixel::YUV420P,
            self.encoder.width(),
            self.encoder.height(),
        )?;
        frame.set_pts(Some(pts));
        self.encoder.send_frame(&frame)?;
        self.write_packets()
    }

    fn write_packets(&mut self) -> Result<(), ChannelError> {
        let clock = self.encoder.time_base();
        drain(&mut self.encoder, |mut packet| {
            packet.set_stream(0);
            if packet.duration() == 0 {
                packet.set_duration(1);
            }
            packet.rescale_ts(clock, self.time_base);
            packet.write_interleaved(&mut self.output)?;
            Ok(())
        })
    }

    pub(super) fn finish(mut self) -> Result<(), ChannelError> {
        let drained = self
            .encoder
            .send_eof()
            .map_err(ChannelError::from)
            .and_then(|()| self.write_packets());
        drained.and(self.output.write_trailer().map_err(Into::into))
    }
}
