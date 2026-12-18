//! Fixed and per-frame text on RGB24 images.
use crate::{canvas::Cache, text, typeface::Typeface};
use roomkit::{
    ChannelError,
    video::{FilterContext, Overlay, OverlayPosition, VideoFilterProvider, VideoFrame},
};
use serde_json::json;

/// Watermark text and drawing options.
#[derive(Debug, Clone)]
pub struct WatermarkFilterOptions {
    /// Supports `{frame}` (sequence number) and `{timestamp}` (current local HH:MM:SS).
    pub text: String,
    /// One of `top-left`, `top-right`, `bottom-left`, `bottom-right` or `center`.
    pub position: String,
    /// Text color in RGB order.
    pub color: [u8; 3],
    /// Solid RGB background, or `None` to leave the image behind the text visible.
    pub bg_color: Option<[u8; 3]>,
    /// Text scale, relative to the standard 32-pixel height.
    pub font_scale: f64,
    /// Stroke thickness in pixels.
    pub thickness: u32,
}

impl Default for WatermarkFilterOptions {
    fn default() -> Self {
        Self {
            text: "RECORDING".into(),
            position: "top-right".into(),
            color: [255; 3],
            bg_color: Some([0; 3]),
            font_scale: 0.6,
            thickness: 1,
        }
    }
}

/// Draw a mark on each RGB24 frame without changing the filter context.
pub struct WatermarkFilter {
    template: String,
    layer: Overlay,
    font: Typeface,
    cache: Cache,
}

impl std::fmt::Debug for WatermarkFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatermarkFilter")
            .field("position", &self.layer.position)
            .finish_non_exhaustive()
    }
}

impl WatermarkFilter {
    /// Prepare the template and load an installed font.
    ///
    /// # Errors
    /// Invalid position or a missing system font.
    pub fn new(options: WatermarkFilterOptions) -> Result<Self, ChannelError> {
        let position = match options.position.as_str() {
            "top-left" => OverlayPosition::TopLeft,
            "top-right" => OverlayPosition::TopRight,
            "bottom-left" => OverlayPosition::BottomLeft,
            "bottom-right" => OverlayPosition::BottomRight,
            "center" => OverlayPosition::Center,
            _ => return Err("invalid watermark position".into()),
        };
        let layer = Overlay {
            id: "watermark".into(),
            position,
            style: [
                ("color".into(), json!(options.color)),
                ("bg_color".into(), json!(options.bg_color)),
                ("font_scale".into(), json!(options.font_scale)),
                ("thickness".into(), json!(options.thickness)),
                ("padding".into(), json!(4)),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        Ok(Self {
            template: options.text,
            layer,
            font: Typeface::load()?,
            cache: Cache::default(),
        })
    }

    fn resolve_text(&self, sequence: u64) -> String {
        let mut text = self.template.clone();
        if text.contains("{timestamp}") {
            text = text.replace(
                "{timestamp}",
                &jiff::Zoned::now().strftime("%H:%M:%S").to_string(),
            );
        }
        if text.contains("{frame}") {
            text = text.replace("{frame}", &sequence.to_string());
        }
        text
    }
}

impl VideoFilterProvider for WatermarkFilter {
    fn name(&self) -> &'static str {
        "watermark"
    }

    fn filter(
        &self,
        frame: &VideoFrame,
        _context: &mut FilterContext,
    ) -> Result<VideoFrame, ChannelError> {
        if frame.codec != "raw_rgb24" {
            return Ok(frame.clone());
        }
        let layer = Overlay {
            content: self.resolve_text(frame.sequence).into(),
            ..self.layer.clone()
        };
        let size = (frame.width, frame.height);
        let Some(patch) = self.cache.get(&layer, size, || {
            text::render(&self.font, &layer, text::Kind::Watermark, size)
        })?
        else {
            return Ok(frame.clone());
        };
        let mut pixels = frame.data.to_vec();
        patch.blit(&mut pixels, &layer, frame.width, frame.height)?;
        Ok(VideoFrame {
            data: pixels.into(),
            ..frame.clone()
        })
    }

    fn reset(&self) {
        self.cache.clear();
    }

    fn close(&self) -> Result<(), ChannelError> {
        self.reset();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placeholders_are_resolved_together() -> Result<(), ChannelError> {
        let mark = WatermarkFilter::new(WatermarkFilterOptions {
            text: "{frame}/{timestamp}/{frame}".into(),
            ..Default::default()
        })?;
        let before = jiff::Zoned::now().strftime("%H:%M:%S").to_string();
        let text = mark.resolve_text(42);
        let after = jiff::Zoned::now().strftime("%H:%M:%S").to_string();
        assert!(text == format!("42/{before}/42") || text == format!("42/{after}/42"));
        Ok(())
    }
}
