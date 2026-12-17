//! Redact the channel's RGB frame before overlays, media taps or recording.
use super::{ChannelError, VideoFrame, tracking::Tracker};
use image::{RgbImage, imageops};

pub(super) fn blur(frame: &VideoFrame, tracker: &Tracker) -> Result<VideoFrame, ChannelError> {
    let mut regions = tracker.regions().peekable();
    if regions.peek().is_none() {
        return Ok(frame.clone());
    }
    let mut output = RgbImage::from_raw(frame.width, frame.height, frame.data.to_vec())
        .ok_or("invalid RGB image for face blur")?;
    for region in regions {
        redact(&mut output, region);
    }
    Ok(VideoFrame {
        data: output.into_raw().into(),
        ..frame.clone()
    })
}

fn redact(image: &mut RgbImage, [left, top, right, bottom]: [f64; 4]) {
    // Face boxes can be tight around the eyes and mouth. Cover the forehead
    // and chin as well, rounding the padded edges outwards at the border.
    let (x, width) = padded(left, right, image.width(), 0.25);
    let (y, height) = padded(top, bottom, image.height(), 0.35);
    let crop = imageops::crop_imm(image, x, y, width, height);
    // Bound the remaining detail independently of the face's on-screen size.
    let tiny = imageops::thumbnail(&*crop, width.min(6), height.min(6));
    let soft = imageops::blur(&tiny, 1.4);
    let mask = imageops::resize(&soft, width, height, imageops::FilterType::Triangle);
    imageops::replace(image, &mask, x.into(), y.into());
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "normalized edges are clamped to the image before conversion"
)]
fn padded(start: f64, end: f64, extent: u32, ratio: f64) -> (u32, u32) {
    let margin = (end - start) * ratio;
    let lo = ((start - margin).max(0.) * f64::from(extent)).floor() as u32;
    let hi = ((end + margin).min(1.) * f64::from(extent)).ceil() as u32;
    (lo, hi - lo)
}

pub(super) fn black(frame: &VideoFrame) -> VideoFrame {
    // Never allocate from an unchecked dimension in a malformed input.
    let bytes = frame
        .width
        .checked_mul(frame.height)
        .and_then(|n| n.checked_mul(3));
    let (width, height, len) = match bytes {
        Some(n) if n > 0 && (n as usize == frame.data.len() || n <= 4096 * 2160 * 3) => {
            (frame.width, frame.height, n as usize)
        }
        _ => (1, 1, 3),
    };
    VideoFrame {
        width,
        height,
        codec: "raw_rgb24".into(),
        data: vec![0; len].into(),
        ..frame.clone()
    }
}
