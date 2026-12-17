//! RoomKit stores tight rows. `FFmpeg` can pad each plane independently.
use bytes::Bytes;
use ffmpeg_next::{
    format::Pixel,
    frame::Video,
    software::scaling::{Context, Flags},
};
use roomkit::{ChannelError, video::VideoFrame};

pub(super) fn pixel(name: &str) -> Result<Pixel, ChannelError> {
    match name {
        "rgb24" => Ok(Pixel::RGB24),
        "bgr24" => Ok(Pixel::BGR24),
        "yuv420p" => Ok(Pixel::YUV420P),
        "nv12" => Ok(Pixel::NV12),
        _ => Err("expected rgb24, bgr24, yuv420p or nv12".into()),
    }
}

struct Plane {
    row_bytes: usize,
    rows: usize,
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "Only the four RoomKit formats are supported. FFmpeg pixel formats vary by build."
)]
fn layout(format: Pixel, width: u32, height: u32) -> Result<Vec<Plane>, ChannelError> {
    // Keep FFmpeg's signed dimensions and byte offsets representable.
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > i32::MAX as u64 / 3 {
        return Err("invalid video dimensions".into());
    }
    let (w, h) = (width as usize, height as usize);
    let plane = |row_bytes, rows| Plane { row_bytes, rows };
    match format {
        Pixel::RGB24 | Pixel::BGR24 => Ok(vec![plane(3 * w, h)]),
        Pixel::YUV420P | Pixel::NV12 if !w.is_multiple_of(2) || !h.is_multiple_of(2) => {
            Err("4:2:0 video requires even dimensions".into())
        }
        Pixel::YUV420P => Ok(vec![plane(w, h), plane(w / 2, h / 2), plane(w / 2, h / 2)]),
        Pixel::NV12 => Ok(vec![plane(w, h), plane(w, h / 2)]),
        _ => Err("unsupported raw pixel format".into()),
    }
}

fn allocate(
    format: Pixel,
    width: u32,
    height: u32,
    planes: &[Plane],
) -> Result<Video, ChannelError> {
    let frame = Video::new(format, width, height);
    if frame.planes() != planes.len()
        || planes
            .iter()
            .enumerate()
            .any(|(i, plane)| frame.stride(i) < plane.row_bytes)
    {
        return Err("could not allocate video planes".into());
    }
    Ok(frame)
}

pub(super) fn unpack(frame: &VideoFrame) -> Result<Video, ChannelError> {
    unpack_bytes(&frame.codec, frame.width, frame.height, &frame.data)
}

pub(super) fn unpack_bytes(
    codec: &str,
    width: u32,
    height: u32,
    data: &[u8],
) -> Result<Video, ChannelError> {
    let format = pixel(codec.strip_prefix("raw_").ok_or("expected raw video")?)?;
    let planes = layout(format, width, height)?;
    let expected: usize = planes.iter().map(|p| p.row_bytes * p.rows).sum();
    if expected != data.len() {
        return Err("video buffer length does not match its pixel format and dimensions".into());
    }
    let mut output = allocate(format, width, height, &planes)?;
    let mut data = data;
    for (i, plane) in planes.iter().enumerate() {
        let stride = output.stride(i);
        for row in output.data_mut(i).chunks_exact_mut(stride).take(plane.rows) {
            let (src, rest) = data
                .split_at_checked(plane.row_bytes)
                .ok_or("short video row")?;
            row.get_mut(..plane.row_bytes)
                .ok_or("short plane stride")?
                .copy_from_slice(src);
            data = rest;
        }
    }
    if !data.is_empty() {
        return Err("incomplete video planes".into());
    }
    Ok(output)
}

pub(super) fn convert(
    input: &Video,
    format: Pixel,
    width: u32,
    height: u32,
) -> Result<Video, ChannelError> {
    let planes = layout(format, width, height)?;
    let mut output = allocate(format, width, height, &planes)?;
    let mut scaler = Context::get(
        input.format(),
        input.width(),
        input.height(),
        format,
        width,
        height,
        Flags::BICUBIC,
    )?;
    scaler.run(input, &mut output)?;
    Ok(output)
}

pub(super) fn pack(frame: &Video) -> Result<Bytes, ChannelError> {
    let planes = layout(frame.format(), frame.width(), frame.height())?;
    let size: usize = planes.iter().map(|p| p.row_bytes * p.rows).sum();
    let mut data = Vec::with_capacity(size);
    for (i, plane) in planes.iter().enumerate() {
        let stride = frame.stride(i);
        for row in frame.data(i).chunks_exact(stride).take(plane.rows) {
            data.extend_from_slice(row.get(..plane.row_bytes).ok_or("short plane stride")?);
        }
    }
    if data.len() != size {
        return Err("incomplete video planes".into());
    }
    Ok(data.into())
}
