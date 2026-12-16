//! Native camera negotiation and RGB conversion, confined to the capture thread.
use std::{io::Cursor, sync::Arc};

use image::{DynamicImage, ImageDecoder, codecs::jpeg::JpegDecoder};
#[cfg(any(test, not(any(target_os = "macos", target_os = "ios"))))]
use nokhwa::utils::CameraFormat;
use nokhwa::{
    Buffer, Camera, FormatDecoder,
    pixel_format::RgbFormat,
    utils::{CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType},
};
use roomkit::ChannelError;

use crate::LocalVideoOptions;

pub(crate) struct Rgb {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: Vec<u8>,
}

pub(crate) type ReadFrame = Box<dyn FnMut() -> Result<Rgb, ChannelError>>;
pub(crate) type Open = Arc<
    dyn Fn(LocalVideoOptions, &dyn Fn() -> bool) -> Result<ReadFrame, ChannelError> + Send + Sync,
>;

pub(crate) fn open(
    options: LocalVideoOptions,
    cancelled: &dyn Fn() -> bool,
) -> Result<ReadFrame, ChannelError> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    wait_for_permission(request_permission, cancelled)?;
    if cancelled() {
        return Err("camera opening cancelled".into());
    }

    let mut camera = configure(options)
        .map_err(|error| format!("cannot open camera {}: {error}", options.device))?;
    if cancelled() {
        return Err("camera opening cancelled".into());
    }
    camera.open_stream()?;
    Ok(Box::new(move || decode(&camera.frame()?)))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn request_permission() -> std::sync::mpsc::Receiver<bool> {
    let (answer, permission) = std::sync::mpsc::channel();
    nokhwa::nokhwa_initialize(move |granted| {
        let _ = answer.send(granted);
    });
    permission
}

#[cfg(any(test, target_os = "macos", target_os = "ios"))]
pub(crate) fn wait_for_permission(
    request: impl FnOnce() -> std::sync::mpsc::Receiver<bool>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ChannelError> {
    use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
    if cancelled() {
        return Err("camera opening cancelled".into());
    }
    let permission = request();
    loop {
        if cancelled() {
            return Err("camera opening cancelled".into());
        }
        match permission.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(true) if !cancelled() => return Ok(()),
            Ok(true) => return Err("camera opening cancelled".into()),
            Ok(false) | Err(Disconnected) => return Err("camera permission denied".into()),
            Err(Timeout) => {}
        }
    }
}

// AVFoundation enumerates complete formats at open. A second enumeration
// through compatible_list_by_resolution excludes the queried pixel format
// in Nokhwa 0.10.11, leaving single-format cameras with no usable mode.
#[cfg(any(test, target_os = "macos", target_os = "ios"))]
fn apple_requests(options: LocalVideoOptions) -> [RequestedFormatType; 2] {
    [
        RequestedFormatType::HighestResolution(nokhwa::utils::Resolution::new(
            options.width,
            options.height,
        )),
        RequestedFormatType::None,
    ]
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn configure(options: LocalVideoOptions) -> Result<Camera, ChannelError> {
    let open = |mode| {
        Camera::new(
            CameraIndex::Index(options.device),
            RequestedFormat::new::<RgbFormat>(mode),
        )
    };
    let [preferred, fallback] = apple_requests(options);
    Ok(open(preferred).or_else(|_| open(fallback))?)
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn configure(options: LocalVideoOptions) -> Result<Camera, ChannelError> {
    let mut camera = Camera::new(
        CameraIndex::Index(options.device),
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::None),
    )?;
    let mode = closest(camera.compatible_camera_formats()?, options)
        .ok_or("camera has no compatible color mode")?;
    if mode != camera.camera_format() {
        camera.set_camera_requset(RequestedFormat::new::<RgbFormat>(
            RequestedFormatType::Exact(mode),
        ))?;
    }
    Ok(camera)
}

// Compare complete modes, since a camera may expose different frame rates at
// different resolutions. Prefer uncompressed video when the modes tie.
#[cfg(any(test, not(any(target_os = "macos", target_os = "ios"))))]
fn closest(modes: Vec<CameraFormat>, requested: LocalVideoOptions) -> Option<CameraFormat> {
    modes
        .into_iter()
        .filter(|mode| RgbFormat::FORMATS.contains(&mode.format()) && mode.frame_rate() > 0)
        .min_by_key(|mode| {
            let dx = u128::from(mode.width().abs_diff(requested.width));
            let dy = u128::from(mode.height().abs_diff(requested.height));
            (
                dx * dx + dy * dy,
                mode.frame_rate().abs_diff(requested.fps),
                mode.format() == FrameFormat::MJPEG,
            )
        })
}

fn decode(buffer: &Buffer) -> Result<Rgb, ChannelError> {
    let size = buffer.resolution();
    let (width, height) = (size.width(), size.height());
    let data = if buffer.source_frame_format() == FrameFormat::MJPEG {
        let decoder = JpegDecoder::new(Cursor::new(buffer.buffer()))?;
        if decoder.dimensions() != (width, height) {
            return Err("JPEG dimensions disagree with the camera mode".into());
        }
        DynamicImage::from_decoder(decoder)?.into_rgb8().into_raw()
    } else {
        let packed = packed_bytes(buffer, width, height)?;
        RgbFormat::write_output(buffer.source_frame_format(), size, packed)?
    };
    Ok(Rgb {
        width,
        height,
        data,
    })
}

// V4L2 can return the entire page-aligned mapping, including trailing bytes.
// Only the packed image belongs to the decoder. Never pad a short read.
fn packed_bytes(buffer: &Buffer, width: u32, height: u32) -> Result<&[u8], ChannelError> {
    let pixels = u64::from(width) * u64::from(height);
    let size = match buffer.source_frame_format() {
        FrameFormat::RAWRGB | FrameFormat::RAWBGR => pixels.checked_mul(3),
        FrameFormat::YUYV if width.is_multiple_of(2) => pixels.checked_mul(2),
        FrameFormat::NV12 if width.is_multiple_of(2) && height.is_multiple_of(2) => {
            pixels.checked_add(pixels / 2)
        }
        FrameFormat::GRAY => Some(pixels),
        FrameFormat::MJPEG | FrameFormat::NV12 | FrameFormat::YUYV => None,
    };
    size.and_then(|count| usize::try_from(count).ok())
        .and_then(|count| buffer.buffer().get(..count))
        .ok_or_else(|| "incomplete or invalid raw camera frame".into())
}

#[cfg(test)]
mod tests;
