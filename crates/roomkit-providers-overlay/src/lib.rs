#![doc = include_str!("../README.md")]

mod canvas;
mod censor;
mod picture;
mod text;
mod typeface;
mod watermark;

pub use censor::{CensorVideoFilter, CensorVideoFilterOptions};
pub use watermark::{WatermarkFilter, WatermarkFilterOptions};

use canvas::{Cache, Patch};
use roomkit::{
    ChannelError, ConversationStore, RoomKit,
    video::{Overlay, OverlayFilter, OverlayRenderer, SubtitleManager, SubtitleManagerOptions},
};
use std::sync::Arc;
use typeface::Typeface;

/// Draw multiple lines with an installed TrueType or OpenType font.
#[derive(Debug)]
pub struct TextOverlayRenderer {
    cache: Cache,
    font: Typeface,
}

/// Draw styled text or a JSON table with headers and rows.
#[derive(Debug)]
pub struct RichOverlayRenderer {
    cache: Cache,
    font: Typeface,
}

/// Decode PNG and JPEG overlays with optional scaling and per-pixel alpha.
#[derive(Debug, Default)]
pub struct ImageOverlayRenderer {
    cache: Cache,
}

impl TextOverlayRenderer {
    /// Find an installed font supporting Latin text.
    ///
    /// # Errors
    /// No supported system font was found.
    pub fn new() -> Result<Self, ChannelError> {
        Ok(Self {
            cache: Cache::default(),
            font: Typeface::load()?,
        })
    }
    fn patch(&self, layer: &Overlay, frame: (u32, u32)) -> Result<Option<Patch>, ChannelError> {
        text::render(&self.font, layer, text::Kind::Plain, frame)
    }
}

impl RichOverlayRenderer {
    /// Find an installed font supporting Latin text.
    ///
    /// # Errors
    /// No supported system font was found.
    pub fn new() -> Result<Self, ChannelError> {
        Ok(Self {
            cache: Cache::default(),
            font: Typeface::load()?,
        })
    }
    fn patch(&self, layer: &Overlay, frame: (u32, u32)) -> Result<Option<Patch>, ChannelError> {
        text::render(&self.font, layer, text::Kind::Rich, frame)
    }
}

impl ImageOverlayRenderer {
    /// Start with an empty image cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

macro_rules! renderer {
    ($name:ident, $kind:literal, $build:expr) => {
        impl OverlayRenderer for $name {
            fn overlay_type(&self) -> &str {
                $kind
            }
            fn render(
                &self,
                canvas: &mut [u8],
                overlay: &Overlay,
                frame_width: u32,
                frame_height: u32,
            ) -> Result<(), ChannelError> {
                let frame = (frame_width, frame_height);
                if let Some(patch) = self
                    .cache
                    .get(overlay, frame, || $build(self, overlay, frame))?
                {
                    patch.blit(canvas, overlay, frame_width, frame_height)?;
                }
                Ok(())
            }
            fn invalidate_cache(&self, overlay_id: &str) {
                self.cache.remove(overlay_id);
            }
            fn clear_cache(&self) {
                self.cache.clear();
            }
        }
    };
}
renderer!(TextOverlayRenderer, "text", TextOverlayRenderer::patch);
renderer!(RichOverlayRenderer, "rich", RichOverlayRenderer::patch);
renderer!(
    ImageOverlayRenderer,
    "image",
    |_, layer, _| picture::decode(layer)
);

/// Attach subtitles to an existing filter or create one with native text rendering.
/// Use one filter per room and set `options.room_id` to restrict its source.
///
/// # Errors
/// Returns an error when font selection or transcription hook registration fails.
pub fn subtitle_overlay(
    kit: &RoomKit<impl ConversationStore>,
    overlay_filter: Option<Arc<OverlayFilter>>,
    options: SubtitleManagerOptions,
) -> Result<Arc<OverlayFilter>, ChannelError> {
    let filter = match overlay_filter {
        Some(filter) => filter,
        None => Arc::new(OverlayFilter::new(vec![Arc::new(
            TextOverlayRenderer::new()?,
        )])),
    };
    Ok(SubtitleManager::new(kit, filter, options)?.overlay_filter())
}
