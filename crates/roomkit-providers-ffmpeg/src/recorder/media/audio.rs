//! Interleaved PCM on the source clock, buffered to whole encoder frames.
use super::{super::muxer::Packets, ticks};
use av::{
    ChannelLayout,
    format::{Sample, context::Output, sample::Type::Packed},
};
use ffmpeg_next as av;
use roomkit::{
    ChannelError,
    recorder::{MediaRecordingConfig, RecordingTrack},
};

pub(super) struct Audio {
    encoder: av::encoder::Audio,
    pub(super) packets: Packets,
    converter: av::software::resampling::Context,
    input: Sample,
    signed_byte: bool,
    stride: usize,
    block: usize,
    buffer: Vec<u8>,
    cursor: i64,
}

impl Audio {
    pub(super) fn add(
        output: &mut Output,
        config: &MediaRecordingConfig,
        track: &RecordingTrack,
    ) -> Result<Self, ChannelError> {
        let rate = track.sample_rate.unwrap_or(config.audio_sample_rate);
        let layout = if track.channels == Some(2) {
            ChannelLayout::STEREO
        } else {
            ChannelLayout::MONO
        };
        let input = match track.codec.as_str() {
            "pcm_s8" | "pcm_u8" => Sample::U8(Packed),
            "pcm_s32le" => Sample::I32(Packed),
            "pcm_f32le" => Sample::F32(Packed),
            "" | "pcm_s16le" => Sample::I16(Packed),
            _ => {
                tracing::warn!("unknown audio codec, assuming PCM16 little endian");
                Sample::I16(Packed)
            }
        };
        let encoder = open(output, &config.audio_codec, rate, layout)?;
        let converter = av::software::resampling::Context::get(
            input,
            layout,
            rate,
            encoder.format(),
            layout,
            rate,
        )?;
        let mut stream = output.add_stream(encoder.codec())?;
        stream.set_time_base(encoder.time_base());
        stream.set_parameters(&encoder);
        let stride = input.bytes() * usize::try_from(layout.channels())?;
        let samples = match encoder.frame_size() {
            0 => 1024,
            n => n,
        };
        let block = usize::try_from(samples)? * stride;
        Ok(Self {
            encoder,
            packets: Packets::new(stream.index()),
            converter,
            input,
            signed_byte: track.codec == "pcm_s8",
            stride,
            block,
            buffer: Vec::with_capacity(block),
            cursor: 0,
        })
    }

    pub(super) fn push(
        &mut self,
        output: &mut Output,
        mut data: &[u8],
        elapsed: Option<f64>,
    ) -> Result<(), ChannelError> {
        if !data.len().is_multiple_of(self.stride) {
            return Err("partial PCM sample".into());
        }
        let rate = self.encoder.rate();
        let target = ticks(elapsed, rate)?.unwrap_or(self.cursor);
        let gap = target.saturating_sub(self.cursor);
        if gap > i64::from(rate / 10) {
            // Fill in bounded blocks, even when the next speaker starts much later.
            let silence = if self.input == Sample::U8(Packed) {
                128
            } else {
                0
            };
            while self.cursor < target {
                let count = usize::try_from(target - self.cursor)?.min(self.free());
                self.buffer
                    .resize(self.buffer.len() + count * self.stride, silence);
                self.advance(output, count)?;
            }
        } else {
            self.cursor = self.cursor.max(target);
        }
        while !data.is_empty() {
            let count = self.free().min(data.len() / self.stride);
            let (part, rest) = data.split_at(count * self.stride);
            if self.signed_byte {
                // FFmpeg has only unsigned 8-bit samples.
                self.buffer.extend(part.iter().map(|s| s ^ 128));
            } else {
                self.buffer.extend_from_slice(part);
            }
            self.advance(output, count)?;
            data = rest;
        }
        Ok(())
    }

    fn free(&self) -> usize {
        (self.block - self.buffer.len()) / self.stride
    }

    fn advance(&mut self, output: &mut Output, count: usize) -> Result<(), ChannelError> {
        self.cursor = self
            .cursor
            .checked_add(i64::try_from(count)?)
            .ok_or("audio clock overflow")?;
        if self.buffer.len() == self.block {
            self.encode(output)?;
        }
        Ok(())
    }

    fn encode(&mut self, output: &mut Output) -> Result<(), ChannelError> {
        let samples = self.buffer.len() / self.stride;
        if samples == 0 {
            return Ok(());
        }
        let mut frame = av::frame::Audio::new(self.input, samples, self.encoder.channel_layout());
        frame.set_rate(self.encoder.rate());
        if frame.planes() != 1 {
            return Err("could not allocate PCM frame".into());
        }
        let bytes = frame
            .data_mut(0)
            .get_mut(..self.buffer.len())
            .ok_or("short PCM frame")?;
        bytes.copy_from_slice(&self.buffer);
        self.buffer.clear();
        #[cfg(target_endian = "big")]
        for sample in bytes.chunks_exact_mut(self.input.bytes()) {
            sample.reverse();
        }
        let mut converted = av::frame::Audio::empty();
        self.converter.run(&frame, &mut converted)?;
        converted.set_pts(Some(self.cursor - i64::try_from(samples)?));
        self.encoder.send_frame(&converted)?;
        self.packets.drain(&mut self.encoder, output)
    }

    pub(super) fn flush(&mut self, output: &mut Output) -> Result<(), ChannelError> {
        self.encode(output)?;
        self.encoder.send_eof()?;
        self.packets.drain(&mut self.encoder, output)
    }
}

fn open(
    output: &Output,
    name: &str,
    rate: u32,
    layout: ChannelLayout,
) -> Result<av::encoder::Audio, ChannelError> {
    if name.contains('\0') || rate == 0 {
        return Err("invalid audio encoder or rate".into());
    }
    let codec = av::encoder::find_by_name(name)
        .filter(av::Codec::is_audio)
        .ok_or("audio encoder unavailable")?;
    let format = codec
        .audio()?
        .formats()
        .and_then(|mut f| f.next())
        .ok_or("missing audio format")?;
    let mut ctx = av::codec::Context::new_with_codec(codec)
        .encoder()
        .audio()?;
    let rate = i32::try_from(rate)?;
    ctx.set_rate(rate);
    ctx.set_time_base((1, rate));
    ctx.set_channel_layout(layout);
    ctx.set_format(format);
    if output
        .format()
        .flags()
        .contains(av::format::Flags::GLOBAL_HEADER)
    {
        ctx.set_flags(av::codec::Flags::GLOBAL_HEADER);
    }
    Ok(ctx.open_as(codec)?)
}
