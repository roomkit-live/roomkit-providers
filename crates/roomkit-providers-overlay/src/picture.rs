use super::canvas::{MAX_SIDE, Patch, dimensions, size};
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};
use roomkit::{
    ChannelError,
    video::{Overlay, OverlayContent},
};
use std::io::Cursor;

pub(super) fn decode(layer: &Overlay) -> Result<Option<Patch>, ChannelError> {
    let OverlayContent::Image(data) = &layer.content else {
        return Ok(None);
    };
    if data.len() > 32 * 1024 * 1024 {
        return Err("oversized encoded overlay".into());
    }
    let Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) = image::guess_format(data) else {
        return Ok(None);
    };
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let Ok(image) = reader.decode() else {
        return Ok(None);
    };
    let (w, h) = (image.width(), image.height());
    dimensions(w, h)?;
    let (target_w, target_h) = match (size(layer, "width", 0)?, size(layer, "height", 0)?) {
        (0, 0) => (w, h),
        (x, 0) => (x, (x * h / w).max(1)),
        (0, y) => ((y * w / h).max(1), y),
        requested => requested,
    };
    dimensions(target_w, target_h)?;
    let pixels = if (target_w, target_h) == (w, h) {
        image.into_rgba8()
    } else {
        image
            .resize_exact(target_w, target_h, FilterType::Triangle)
            .into_rgba8()
    };
    Ok(Some(Patch {
        pixels,
        padding: size(layer, "padding", 10)?,
    }))
}
