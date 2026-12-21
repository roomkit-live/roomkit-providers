//! Single-frame queries shared by remote vision providers and language bindings.

use std::pin::Pin;

use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use roomkit::{
    ChannelError,
    model::Metadata,
    video::{VideoFrame, VideoFuture, VisionResult},
};
use roomkit_ai::ProviderError;

/// The standard single-frame request.
pub const PROMPT: &str = "Describe what you see in this image briefly and precisely. \
    Include key objects, people, actions, and any visible text.";

/// A typed response for callers that distinguish schema failures from transport errors.
pub type Analysis<'a> =
    Pin<Box<dyn Future<Output = Result<VisionResult, ProviderError>> + Send + 'a>>;

/// A single JPEG request. Bindings with their own frame encoders can skip transcoding.
pub trait JpegVision: Send + Sync + 'static {
    /// Analyze one JPEG and optionally enforce a response schema.
    fn analyze_jpeg<'a>(
        &'a self,
        jpeg: &'a [u8],
        prompt: Option<&'a str>,
        schema: Option<&'a Metadata>,
    ) -> Analysis<'a>;
}

/// Encode a decoded frame away from the async executor.
pub fn analyze<'a>(
    provider: &'a dyn JpegVision,
    frame: &VideoFrame,
    prompt: Option<&'a str>,
    schema: Option<&'a Metadata>,
) -> VideoFuture<'a, VisionResult> {
    let frame = frame.clone();
    Box::pin(async move {
        let jpeg = frame_to_jpeg(frame).await?;
        Ok(provider.analyze_jpeg(&jpeg, prompt, schema).await?)
    })
}

/// Encode one packed frame in a blocking worker shared by the SDK and its bindings.
///
/// # Errors
/// Returns an error for unsupported or malformed frames, JPEG encoding
/// failures, or a worker that cannot finish.
pub async fn frame_to_jpeg(frame: VideoFrame) -> Result<Vec<u8>, ChannelError> {
    tokio::task::spawn_blocking(move || encode(&frame)).await?
}

fn encode(frame: &VideoFrame) -> Result<Vec<u8>, ChannelError> {
    if matches!(frame.codec.as_str(), "jpeg" | "mjpeg") {
        return Ok(frame.data.to_vec());
    }
    let (width, height) = (frame.width, frame.height);
    if !matches!(frame.codec.as_str(), "raw_rgb24" | "raw_bgr24")
        || !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || frame.data.len() != width as usize * height as usize * 3
    {
        return Err("Expected a packed RGB24, BGR24 or JPEG frame".into());
    }
    let mut bgr;
    let rgb = if frame.codec == "raw_bgr24" {
        bgr = frame.data.to_vec();
        for pixel in bgr.as_chunks_mut::<3>().0 {
            pixel.swap(0, 2);
        }
        &bgr[..]
    } else {
        &frame.data[..]
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 85).encode(
        rgb,
        width,
        height,
        ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roomkit::video::VideoFrameOptions;

    #[test]
    fn bgr_and_rgb_encode_the_same_pixel() -> Result<(), ChannelError> {
        let frame = |codec: &str, data: Vec<u8>| {
            VideoFrame::new(
                data.into(),
                VideoFrameOptions {
                    width: 1,
                    height: 1,
                    codec: codec.to_owned(),
                    ..Default::default()
                },
            )
        };
        let rgb = frame("raw_rgb24", vec![255, 0, 0])?;
        let bgr = frame("raw_bgr24", vec![0, 0, 255])?;
        assert_eq!(encode(&rgb)?, encode(&bgr)?);
        assert!(encode(&frame("raw_rgb24", vec![0])?).is_err());
        Ok(())
    }
}
