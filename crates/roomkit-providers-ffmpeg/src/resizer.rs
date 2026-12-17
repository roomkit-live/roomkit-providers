use crate::{init, pixels};
use roomkit::{
    ChannelError,
    video::{VideoFrame, VideoResizerProvider},
};

/// Scale raw video only when at least one dimension exceeds the target.
#[derive(Debug, Clone, Copy)]
pub struct FfmpegVideoResizer {
    width: u32,
    height: u32,
    keep_aspect: bool,
}

impl Default for FfmpegVideoResizer {
    fn default() -> Self {
        Self {
            width: 640,
            height: 480,
            keep_aspect: true,
        }
    }
}

impl FfmpegVideoResizer {
    /// Fit within a bounding box or resize to the exact target.
    ///
    /// # Errors
    /// Both dimensions must be positive.
    pub fn new(width: u32, height: u32, keep_aspect: bool) -> Result<Self, ChannelError> {
        if width == 0 || height == 0 {
            return Err("width and height must be positive".into());
        }
        Ok(Self {
            width,
            height,
            keep_aspect,
        })
    }

    fn dimensions(self, width: u32, height: u32) -> (u32, u32) {
        if !self.keep_aspect {
            return (self.width, self.height);
        }
        // Round down to even dimensions, as in the PyAV provider.
        let fit = |limit: u32, other: u32, length: u32, divisor: u32| {
            let scaled = u64::from(other) * u64::from(length) / u64::from(divisor);
            (limit.min(u32::try_from(scaled).unwrap_or(limit)) & !1).max(2)
        };
        (
            fit(self.width, self.height, width, height),
            fit(self.height, self.width, height, width),
        )
    }

    fn scale(&self, frame: &VideoFrame) -> Result<VideoFrame, ChannelError> {
        init()?;
        let input = pixels::unpack(frame)?;
        let (width, height) = self.dimensions(frame.width, frame.height);
        let scaled = pixels::convert(&input, input.format(), width, height)?;
        let mut output = frame.clone();
        output.data = pixels::pack(&scaled)?;
        output.width = width;
        output.height = height;
        output.metadata.insert("resizer".into(), self.name().into());
        Ok(output)
    }
}

impl VideoResizerProvider for FfmpegVideoResizer {
    fn name(&self) -> &'static str {
        "FfmpegVideoResizer"
    }

    fn resize(&self, frame: &VideoFrame) -> Result<VideoFrame, ChannelError> {
        if !frame.is_raw() || (frame.width <= self.width && frame.height <= self.height) {
            return Ok(frame.clone());
        }
        match self.scale(frame) {
            Ok(output) => Ok(output),
            Err(error) => {
                tracing::warn!(%error, "video resize failed, preserving original frame");
                Ok(frame.clone())
            }
        }
    }
}
